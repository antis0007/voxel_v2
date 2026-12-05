//! One bounded save worker: immutable captures, durable commits and fallback recovery.
use super::super::regions::{CheckpointEdits, Record, RegionView};
use super::*;
use std::collections::{HashMap, VecDeque};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

mod liveness;

static AUTOSAVE: AtomicBool = AtomicBool::new(true);
static INTERVAL: AtomicUsize = AtomicUsize::new(30);
/// Set once by `--review-save`; every save, autosave and region collection is refused.
static READ_ONLY: AtomicBool = AtomicBool::new(false);
pub(crate) const READ_ONLY_REFUSAL: &str = "Review session is read-only; saving is turned off";
pub fn read_only() -> bool {
    READ_ONLY.load(Ordering::Relaxed)
}
pub(crate) fn set_read_only() {
    READ_ONLY.store(true, Ordering::Relaxed);
}
/// Typed refusal for library edits (import, rename, delete) during a read-only review.
pub(crate) fn ensure_writable(action: &str) -> Result<()> {
    ensure!(!read_only(), "{READ_ONLY_REFUSAL}: {action} refused");
    Ok(())
}
/// True when a read-only review must not touch this path (anything under the save folder).
fn write_refused(path: &Path) -> bool {
    read_only() && path.starts_with(save_directory())
}
pub fn autosave_enabled() -> bool {
    AUTOSAVE.load(Ordering::Relaxed)
}
pub fn set_autosave_enabled(value: bool) {
    AUTOSAVE.store(value, Ordering::Relaxed);
}
pub fn autosave_seconds() -> usize {
    INTERVAL.load(Ordering::Relaxed)
}
pub fn set_autosave_seconds(value: usize) {
    INTERVAL.store(value.clamp(10, 300), Ordering::Relaxed);
}
fn id() -> u64 {
    super::super::regions::checkpoint_id()
}
fn autosave_path() -> PathBuf {
    save_directory().join("autosave.vxw")
}
fn previous(path: &Path) -> PathBuf {
    path.with_extension("prev.vxw")
}
struct Job {
    edits: CheckpointEdits,
    header: Vec<u8>,
    footer: Vec<u8>,
    activity: super::super::activity::Snapshot,
    rules: super::super::rules::Rules,
    progression: Vec<u8>,
    stats: Vec<u8>,
    goals: Vec<u8>,
    cities: Vec<u8>,
    gates: Vec<u8>,
    failure_ledger: Vec<u8>,
    radiation_lots: Vec<u8>,
    lightless: Vec<u8>,
    scripts: Vec<u8>,
    manual: bool,
    publish_slot: bool,
    id: u64,
}
enum Work {
    Save(Job),
    Collect(RegionView),
}
enum Finished {
    Saved(Result<Completed>),
    Collected(Result<super::super::regions::ReclaimStats>),
}
struct Completed {
    instance_id: u64,
    view: RegionView,
    changed: VecDeque<(IVec3, Record)>,
    message: String,
}
pub struct SaveService {
    tx: Option<mpsc::SyncSender<Work>>,
    rx: mpsc::Receiver<Finished>,
    active: bool,
    pending: bool,
    manual: bool,
    publish_slot: bool,
    applying: Option<Completed>,
    session: Option<PathBuf>,
    next_due: Instant,
    retry_capture: Instant,
    next_collect: Instant,
    pub status: Option<String>,
    pub failed: bool,
}
impl SaveService {
    #[cfg(feature = "multiplayer")]
    pub(crate) fn resident() -> Self {
        Self { publish_slot: false, ..Self::new() }
    }

    pub fn new() -> Self {
        let (tx, jobs) = mpsc::sync_channel::<Work>(1);
        let (done, rx) = mpsc::sync_channel(1);
        let spawn = std::thread::Builder::new()
            .name("world-checkpoint".into())
            .spawn(move || {
                let mut reclaimer = Reclaimer::default();
                while let Ok(work) = jobs.recv() {
                    let result = match work {
                        Work::Save(job) => Finished::Saved(
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| persist(job)))
                                .unwrap_or_else(|_| {
                                    Err(anyhow::anyhow!(
                                        "Checkpoint worker panicked; previous commits remain intact"
                                    ))
                                }),
                        ),
                        Work::Collect(view) => Finished::Collected(
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                reclaimer.collect(&view)
                            }))
                            .unwrap_or_else(|_| {
                                Err(anyhow::anyhow!(
                                    "Region collector panicked; remaining files retained"
                                ))
                            }),
                        ),
                    };
                    if done.send(result).is_err() {
                        break;
                    }
                }
            });
        let status = spawn
            .as_ref()
            .err()
            .map(|e| format!("Cannot start save worker: {e}"));
        Self {
            tx: spawn.ok().map(|_| tx),
            rx,
            active: false,
            pending: false,
            manual: false,
            publish_slot: true,
            applying: None,
            session: None,
            next_due: Instant::now(),
            retry_capture: Instant::now(),
            next_collect: Instant::now(),
            status,
            failed: false,
        }
    }
    pub fn request(&mut self, manual: bool) {
        if read_only() {
            // Quit and save-all requests end here so a review never writes the save folder.
            self.pending = false;
            self.manual = false;
            self.status = Some(READ_ONLY_REFUSAL.into());
            return;
        }
        // Requested saves include quitting; map tiles otherwise wait for their own timer.
        crate::egui_ui::map::flush();
        self.retry_capture = Instant::now();
        self.pending = true;
        self.manual |= manual;
        self.failed = false;
        self.status = Some("Saving world in the background…".into());
    }
    pub fn busy(&self) -> bool {
        self.active || self.pending || self.applying.is_some()
    }
    pub(crate) fn json_state(&self) -> serde_json::Value {
        serde_json::json!({"active":self.active,"pending":self.pending,
            "applying":self.applying.as_ref().map_or(0, |done| done.changed.len()),
            "manual":self.manual,"failed":self.failed,"busy":self.busy(),"status":self.status})
    }
    pub(crate) fn diagnostic_state(&self) -> String {
        format!("active={} pending={} applying={} status={:?}", self.active, self.pending,
            self.applying.as_ref().map_or(0, |done| done.changed.len()), self.status)
    }
    /// Called from AboutToWait, including while minimized. Acknowledgements are
    /// incremental so a large compacted index cannot monopolize a frame.
    pub fn tick(&mut self, mut world: Option<&mut World>, player: &Player, day: &DayNightCycle) {
        if read_only() {
            // No autosave and no region reclamation: nothing is ever sent to the worker.
            self.pending = false;
            self.manual = false;
            return;
        }
        if self.applying.is_none() && self.active {
            match self.rx.try_recv() {
                Ok(Finished::Saved(Ok(done))) => self.applying = Some(done),
                Ok(Finished::Saved(Err(e))) => {
                    self.active = false;
                    self.pending = false;
                    self.manual = false;
                    self.failed = true;
                    self.status = Some(format!("Save failed: {e:#}"));
                    self.next_due = Instant::now() + Duration::from_secs(5);
                }
                Ok(Finished::Collected(result)) => {
                    self.active = false;
                    self.next_collect = Instant::now() + Duration::from_secs(1);
                    if let Err(e) = result {
                        self.next_collect = Instant::now() + Duration::from_secs(30);
                        eprintln!("Region reclamation deferred: {e:#}");
                    }
                    return;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.active = false;
                    self.pending = false;
                    self.failed = true;
                    self.status =
                        Some("Save worker stopped; unsaved changes remain in memory".into());
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(done) = self.applying.as_mut() {
            let start = Instant::now();
            for _ in 0..64 {
                let Some((c, r)) = done.changed.pop_front() else {
                    break;
                };
                if let Some(w) = world.as_deref_mut().filter(|w| {
                    w.regions.instance_id == done.instance_id
                        && w.regions.view.root == done.view.root
                }) {
                    w.apply_checkpoint(c, r);
                }
                if start.elapsed() >= Duration::from_millis(2) {
                    break;
                }
            }
            if done.changed.is_empty() {
                self.status = Some(done.message.clone());
                self.applying = None;
                self.active = false;
                self.failed = false;
                self.next_due = Instant::now() + Duration::from_secs(autosave_seconds() as u64);
                self.next_collect = Instant::now() + Duration::from_secs(1);
                return;
            }
        }
        let Some(w) = world else {
            self.session = None;
            self.pending = false;
            self.manual = false;
            return;
        };
        if self.session.as_deref() != Some(w.regions.view.root.as_path()) {
            self.session = Some((*w.regions.view.root).clone());
            self.next_due = Instant::now() + Duration::from_secs(1);
        }
        if !self.active && autosave_enabled() && Instant::now() >= self.next_due {
            self.pending = true;
        }
        if !self.pending && !self.active && Instant::now() >= self.next_collect {
            if self
                .tx
                .as_ref()
                .is_some_and(|tx| tx.try_send(Work::Collect(w.regions.view.clone())).is_ok())
            {
                self.active = true;
            }
            self.next_collect = Instant::now() + Duration::from_secs(1);
        }
        if !self.pending || self.active || Instant::now() < self.retry_capture {
            return;
        }
        let result = (|| -> Result<Option<Job>> {
            super::super::farming::jobs::activity::flush(w);
            let header = session_header(w, player, day)?;
            let footer = session_footer(w, super::SAVE_VERSION);
            let Some(edits) = w.capture_edits()? else {
                return Ok(None);
            };
            Ok(Some(Job {
                edits,
                header,
                footer,
                activity: w.activity.snapshot(),
                rules: w.rules,
                progression: super::super::progression::sidecar::encode(&w.progression, &w.inventory),
                stats: super::super::stats::sidecar::encode(&w.stats),
                goals: super::super::goals::sidecar::encode(&w.goals.completed),
                cities: super::super::city_trade::encode(&w.city_trade),
                gates: super::super::portals::sidecar::encode(&w.portals),
                failure_ledger: super::super::factory::industry::failure::encode(&w.factory.stats.ledger, &w.factory.stats.cooling),
                radiation_lots: super::super::industry::radiation::encode_with(&w.industry.radiation, &w.industry.nuclear, &super::super::industry::radiation::table().ids),
                lightless: super::super::lightless_life::encode(&w.lightless),
                scripts: super::super::factory::script::encode(&w.factory.scripts),
                manual: self.manual,
                publish_slot: self.publish_slot,
                id: id(),
            }))
        })();
        match result {
            Ok(Some(job)) => {
                if self
                    .tx
                    .as_ref()
                    .is_some_and(|tx| tx.try_send(Work::Save(job)).is_ok())
                {
                    self.pending = false;
                    self.manual = false;
                    self.active = true;
                    self.failed = false;
                    self.status = Some("Saving world in the background…".into());
                } else {
                    self.pending = false;
                    self.failed = true;
                    self.next_due = Instant::now() + Duration::from_secs(5);
                    self.status = Some("Save worker unavailable; changes remain in memory".into());
                }
            }
            Ok(None) => {
                self.retry_capture = Instant::now() + Duration::from_millis(100);
                self.status =
                    Some("Saving: paging dirty chunks within the snapshot memory budget…".into())
            }
            Err(e) => {
                self.pending = false;
                self.failed = true;
                self.next_due = Instant::now() + Duration::from_secs(5);
                self.status = Some(format!("Save capture failed: {e:#}"));
            }
        }
    }
}
pub(super) fn write_atomic(path: &Path, bytes: &[u8], serial: u64) -> Result<()> {
    ensure!(!write_refused(path), "{READ_ONLY_REFUSAL}: {}", path.display());
    let temporary = path.with_extension(format!("{serial}.tmp"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)
        .with_context(|| format!("Cannot publish checkpoint {}", path.display()))?;
    sync_parent_dir(path)
}
/// Writes a whole file through a temporary name, fsync and rename; a crash leaves the old or new file.
pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if write_refused(path) {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied,
            format!("{READ_ONLY_REFUSAL}: {}", path.display())));
    }
    let mut name = path.as_os_str().to_owned();
    name.push(".tmp");
    let temporary = std::path::PathBuf::from(name);
    let _ = fs::remove_file(&temporary);
    let mut file = OpenOptions::new().write(true).create_new(true).open(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)?;
    sync_parent_dir(path).map_err(|e| std::io::Error::other(e.to_string()))
}
/// Flushes the directory entry so a power loss cannot drop the rename.
pub(super) fn sync_parent_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        let parent = if parent.as_os_str().is_empty() { Path::new(".") } else { parent };
        fs::File::open(parent)?.sync_all()?;
    }
    // Other platforms cannot open directories as files; nothing to do.
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
fn persist(job: Job) -> Result<Completed> {
    let instance_id = job.edits.instance_id;
    let (view, changed) = job.edits.persist()?;
    let mut footer = job.footer;
    job.activity.encode(&mut footer);
    let bytes = manifest(job.header, &view, &footer, job.id)?;
    let commits = view.root.join("checkpoints");
    fs::create_dir_all(&commits)?;
    let commit = commits.join(format!("commit-{:020}.vxw", job.id));
    write_atomic(&commit, &bytes, job.id)?;
    // Side files follow the manifest so a crash never leaves them newer than the world.
    // Residents and travel are in the checksummed manifest with block inventories.
    // Do not overwrite legacy sidecars: older checkpoints must remain recoverable.
    job.rules.save(&view.root)?;
    super::super::progression::sidecar::save(&view.root, &job.progression)?;
    super::super::stats::sidecar::save(&view.root, &job.stats)?;
    super::super::goals::sidecar::save(&view.root, &job.goals)?;
    super::super::city_trade::save(&view.root, &job.cities)?;
    super::super::portals::sidecar::save(&view.root, &job.gates)?;
    super::super::factory::industry::failure::save(&view.root, &job.failure_ledger)?;
    super::super::industry::radiation::save(&view.root, &job.radiation_lots)?;
    super::super::lightless_life::save(&view.root, &job.lightless)?;
    super::super::factory::script::save(&view.root, &job.scripts)?;
    if job.publish_slot {
        publish_slot(job.manual, job.id, &bytes)?;
    }
    // Retention only removes manifests. Data collection happens on safe reopen.
    let mut retained = checkpoint_paths(&commits);
    retained.sort_by(|a, b| b.cmp(a));
    for path in retained.into_iter().skip(3) {
        let _ = fs::remove_file(path);
    }
    Ok(Completed {
        instance_id,
        view,
        changed: changed.into(),
        message: if job.manual {
            "World saved".into()
        } else {
            "World autosaved".into()
        },
    })
}

fn publish_slot(manual: bool, serial: u64, bytes: &[u8]) -> Result<()> {
    let slot = if manual { quicksave_path() } else { autosave_path() };
    // Slots are discovery pointers. Immutable per-world commits remain durable
    // even if slot replacement is interrupted or another process publishes later.
    let slot_lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(save_directory().join(".checkpoint-lock"))
        .with_context(|| format!("Cannot open save lock in {}", save_directory().display()))?;
    slot_lock.lock()?;
    if read_manifest(&slot)
        .ok()
        .and_then(|b| commit_id(&b))
        .unwrap_or(0)
        < serial
    {
        if let Ok(old) = read_manifest(&slot) {
            write_atomic(&previous(&slot), &old, id())?;
        }
        write_atomic(&slot, bytes, id())?;
    }
    Ok(())
}
pub(super) fn checkpoint_paths(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                n.starts_with("commit-")
                    && (n.ends_with(".vxw") || n.ends_with(".vxs"))
                    && n[7..n.len() - 4].parse::<u64>().is_ok()
            })
        })
        .collect()
}
pub(super) fn read_manifest(path: &Path) -> Result<Vec<u8>> {
    let file = fs::File::open(path)?;
    ensure!(
        file.metadata()?.len() <= MAX_FILE_BYTES,
        "Oversized checkpoint"
    );
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() >= 16 && bytes.len() as u64 <= MAX_FILE_BYTES,
        "Invalid checkpoint size"
    );
    let end = bytes.len() - 8;
    ensure!(
        checksum(&bytes[..end]) == u64::from_le_bytes(bytes[end..].try_into()?),
        "Checkpoint checksum mismatch"
    );
    Ok(bytes)
}
pub(super) fn commit_id(bytes: &[u8]) -> Option<u64> {
    let bytes = super::session::world_bytes(bytes).ok()?;
    if save_version(bytes).ok()? < 5 {
        return None;
    }
    Some(u64::from_le_bytes(
        bytes
            .get(bytes.len().checked_sub(16)?..bytes.len() - 8)?
            .try_into()
            .ok()?,
    ))
}
fn references(bytes: &[u8]) -> Result<(String, HashSet<(IVec3, u64)>)> {
    let bytes = super::session::world_bytes(bytes)?;
    let version = save_version(bytes)?;
    let five = version >= 5;
    if version < 3 {
        return Ok((String::new(), HashSet::new()));
    }
    let mut d = Decoder {
        bytes: &bytes[..bytes.len() - 8],
        offset: super::identity_offset(bytes, version)?,
    };
    let len = d.u32()? as usize;
    ensure!((1..=96).contains(&len), "Invalid world identity");
    let end = d
        .offset
        .checked_add(len)
        .context("World identity overflow")?;
    let name = std::str::from_utf8(
        d.bytes
            .get(d.offset..end)
            .context("Truncated world identity")?,
    )?
    .to_owned();
    ensure!(
        name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        "Invalid world identity"
    );
    d.offset = end;
    let count = d.u32()? as usize;
    ensure!(count <= 1_000_000, "Oversized index");
    let mut segments = HashSet::new();
    for _ in 0..count {
        let c = IVec3::new(d.u32()? as i32, d.u32()? as i32, d.u32()? as i32);
        ensure!(
            c.to_array().iter().all(|v| v.unsigned_abs() <= 32_000),
            "Invalid retained coordinate"
        );
        for _ in 0..8 {
            d.u32()?;
        }
        let generation = if five {
            d.u32()? as u64 | ((d.u32()? as u64) << 32)
        } else {
            0
        };
        segments.insert((
            IVec3::new(
                c.x.div_euclid(8) * 8,
                c.y.div_euclid(8) * 8,
                c.z.div_euclid(8) * 8,
            ),
            generation,
        ));
    }
    Ok((name, segments))
}
fn segment(root: &Path, c: IVec3, g: u64) -> PathBuf {
    if g == 0 {
        root.join(format!(
            "r.{}.{}.{}.vxr",
            c.x.div_euclid(8),
            c.y.div_euclid(8),
            c.z.div_euclid(8)
        ))
    } else {
        root.join(format!(
            "r.{}.{}.{}.{}.vxr",
            c.x.div_euclid(8),
            c.y.div_euclid(8),
            c.z.div_euclid(8),
            g
        ))
    }
}
pub(super) fn validate_extents(view: &RegionView) -> Result<()> {
    let mut sizes = HashMap::new();
    for &c in view.records.keys() {
        let Some(r) = view.records.get(&c) else { continue };
        let path = segment(&view.root, c, r.generation);
        let size = match sizes.get(&path) {
            Some(s) => *s,
            None => {
                let s = fs::metadata(&path)
                    .context("Checkpoint segment missing")?
                    .len();
                sizes.insert(path, s);
                s
            }
        };
        ensure!(
            r.offset
                .checked_add(r.len as u64)
                .is_some_and(|n| n <= size),
            "Checkpoint references a truncated region"
        );
    }
    Ok(())
}
type ManifestRefs = (String, HashSet<(IVec3, u64)>);
#[derive(Default)]
struct Reclaimer {
    cache: HashMap<PathBuf, (u64, u64, Arc<ManifestRefs>)>,
}
impl Reclaimer {
    fn collect(&mut self, view: &RegionView) -> Result<super::super::regions::ReclaimStats> {
        use std::io::{Seek, SeekFrom};
        view.ensure_owner()?;
        // Lock discovery pointers until unlink finishes. A concurrent publisher
        // cannot add a retained reference between the mark and sweep.
        let directory = view.root.parent().and_then(Path::parent).context("Invalid checkpoint storage root")?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(directory.join(".checkpoint-lock"))
            .with_context(|| format!("Cannot open save lock in {}", directory.display()))?;
        if let Err(e) = lock.try_lock() {
            return match e {
                std::fs::TryLockError::WouldBlock => Ok(Default::default()),
                std::fs::TryLockError::Error(e) => Err(e.into()),
            };
        }
        let mut paths = checkpoint_paths(&view.root.join("checkpoints"));
        for slot in [directory.join("quicksave.vxw"), directory.join("autosave.vxw")] {
            for path in [slot.clone(), previous(&slot)] {
                if path.is_file() {
                    paths.push(path);
                }
            }
        }
        for slot in super::session::slots(directory) {
            if slot.is_file() { paths.push(slot); }
        }
        let mut refs = Vec::new();
        let mut seen = HashSet::new();
        for path in paths {
            seen.insert(path.clone());
            let mut file = fs::File::open(&path)?;
            let len = file.metadata()?.len();
            ensure!(
                (16..=MAX_FILE_BYTES).contains(&len),
                "Invalid retained manifest size"
            );
            file.seek(SeekFrom::End(-8))?;
            let mut fingerprint = [0; 8];
            file.read_exact(&mut fingerprint)?;
            let fingerprint = u64::from_le_bytes(fingerprint);
            if let Some((old_len, old_hash, entries)) = self.cache.get(&path)
                && *old_len == len && *old_hash == fingerprint {
                    refs.push(Arc::clone(entries));
                    continue;
                }
            let entries = Arc::new(references(&read_manifest(&path)?)?);
            refs.push(Arc::clone(&entries));
            self.cache.insert(path, (len, fingerprint, entries));
        }
        self.cache.retain(|p, _| seen.contains(p));
        view.reclaim(&refs)
    }
}
