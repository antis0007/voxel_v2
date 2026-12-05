//! Append-only 8x8x8 chunk regions. Records are immutable, checksummed, and
//! published only after sync. Snapshot indices keep old versions readable.
use super::{BlockId, CHUNK_SIZE, ChunkData, World};
use anyhow::{Context, Result, ensure};
use glam::IVec3;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const VOXELS: usize = (CHUNK_SIZE * CHUNK_SIZE * CHUNK_SIZE) as usize;
const MAX_RECORD: usize = 1024 * 1024;
const IO_CAPACITY: usize = 8;
static EDITED_MIB: AtomicUsize = AtomicUsize::new(64);
static SESSION_COUNTER: AtomicUsize = AtomicUsize::new(0);
pub fn edited_budget_mib() -> usize {
    EDITED_MIB.load(Ordering::Relaxed)
}
pub fn set_edited_budget_mib(value: usize) {
    EDITED_MIB.store(value.clamp(16, 1024), Ordering::Relaxed);
}

#[derive(Clone, Debug)]
pub struct Record {
    pub(super) pin: Option<Arc<maintenance::SegmentPin>>,
    pub generation: u64,
    pub offset: u64,
    pub len: u32,
    pub checksum: u64,
    pub version: u64,
    pub resident_bytes: u32,
}

/// Controlled index metadata for source-lifecycle tests; no payload IO occurs.
#[cfg(test)]
pub(crate) fn controlled_source_record(generation:u64)->Record {
    Record{pin:None,generation,offset:generation*64,len:4,checksum:generation*17,version:1,resident_bytes:4}
}

// Copy-on-write roots are partitioned: publishing one edited chunk must not
// clone the complete region directory while render/simulation readers pin it.
const INDEX_BUCKETS: usize = 128;
type Group = Arc<HashMap<IVec3, Record>>;
type Groups = Arc<HashMap<IVec3, Group>>;
type Columns = Arc<HashMap<(i32, i32), Arc<HashSet<i32>>>>;
/// Weak COW root identities permit cheap, ABA-safe freshness checks without
/// retaining the complete persistent record directory.
pub struct RegionStorageIdentity {
    groups: [std::sync::Weak<HashMap<IVec3, Group>>; INDEX_BUCKETS],
}
#[derive(Clone)]
pub struct RegionIndex {
    groups: [Groups; INDEX_BUCKETS],
    columns: [Columns; INDEX_BUCKETS],
    count: usize,
    dirty_groups: std::collections::HashSet<IVec3>,
}
impl Default for RegionIndex {
    fn default() -> Self {
        Self {
            dirty_groups: Default::default(),
            groups: std::array::from_fn(|_| Arc::default()),
            columns: std::array::from_fn(|_| Arc::default()),
            count: 0,
        }
    }
}
impl RegionIndex {
    pub fn storage_identity(&self) -> RegionStorageIdentity {
        RegionStorageIdentity { groups: std::array::from_fn(|i|Arc::downgrade(&self.groups[i])) }
    }
    pub fn matches_storage_identity(&self, old:&RegionStorageIdentity) -> bool {
        self.groups.iter().zip(&old.groups).all(|(a,b)|std::sync::Weak::ptr_eq(&Arc::downgrade(a),b))
    }
    fn bucket(x: i32, y: i32, z: i32) -> usize {
        let h = (x as u32).wrapping_mul(0x8da6b343)
            ^ (y as u32).wrapping_mul(0xd8163841)
            ^ (z as u32).wrapping_mul(0xcb1ab31f);
        ((h ^ (h >> 16)) as usize) & (INDEX_BUCKETS - 1)
    }
    fn group(&self, key: IVec3) -> Option<&Group> {
        self.groups[Self::bucket(key.x, key.y, key.z)].get(&key)
    }
    pub fn len(&self) -> usize {
        self.count
    }
    pub fn get(&self, c: &IVec3) -> Option<&Record> {
        self.group(IVec3::new(
            c.x.div_euclid(8),
            c.y.div_euclid(8),
            c.z.div_euclid(8),
        ))
        .and_then(|g| g.get(c))
    }
    pub fn contains_key(&self, c: &IVec3) -> bool {
        self.get(c).is_some()
    }
    pub fn keys(&self) -> impl Iterator<Item = &IVec3> {
        self.groups
            .iter()
            .flat_map(|b| b.values())
            .flat_map(|g| g.keys())
    }
    pub fn nearby(&self, center: IVec3, radius: i32) -> impl Iterator<Item = &IVec3> {
        let min_x = (center.x - radius).div_euclid(8);
        let max_x = (center.x + radius).div_euclid(8);
        let min_z = (center.z - radius).div_euclid(8);
        let max_z = (center.z + radius).div_euclid(8);
        (min_x..=max_x)
            .flat_map(move |x| {
                (min_z..=max_z).flat_map(move |z| {
                    self.columns[Self::bucket(x, 0, z)]
                        .get(&(x, z))
                        .into_iter()
                        .flat_map(move |ys| {
                            ys.iter()
                                .filter_map(move |&y| self.group(IVec3::new(x, y, z)))
                        })
                })
            })
            .flat_map(|g| g.keys())
            .filter(move |c| c.x.abs_diff(center.x).max(c.z.abs_diff(center.z)) <= radius as u32)
    }
    pub fn insert(&mut self, c: IVec3, r: Record) {
        if self
            .get(&c)
            .is_some_and(|old| (old.version, old.generation) > (r.version, r.generation))
        {
            return;
        }
        let key = IVec3::new(c.x.div_euclid(8), c.y.div_euclid(8), c.z.div_euclid(8));
        let xy = (key.x, key.z);
        let column_bucket = Self::bucket(key.x, 0, key.z);
        if !self.columns[column_bucket]
            .get(&xy)
            .is_some_and(|ys| ys.contains(&key.y))
        {
            Arc::make_mut(
                Arc::make_mut(&mut self.columns[column_bucket])
                    .entry(xy)
                    .or_default(),
            )
            .insert(key.y);
        }
        let group = Arc::make_mut(&mut self.groups[Self::bucket(key.x, key.y, key.z)])
            .entry(key)
            .or_default();
        if Arc::make_mut(group).insert(c, r).is_none() {
            self.count += 1;
        }
        self.dirty_groups.insert(key);
    }
    /// Group keys whose records changed since the last call; a split-index
    /// commit rewrites only these group tables.
    pub fn take_dirty_groups(&mut self) -> Vec<IVec3> {
        let mut keys: Vec<IVec3> = self.dirty_groups.drain().collect();
        keys.sort_by_key(|k| (k.x, k.y, k.z));
        keys
    }
    /// Sorted group table bytes (records then FNV-1a footer); `None` if the group is empty.
    pub fn group_table_bytes(&self, key: IVec3) -> Option<Vec<u8>> {
        let group = self.group(key)?;
        let mut rows: Vec<(&IVec3, &Record)> = group.iter().collect();
        rows.sort_by_key(|(c, _)| (c.x, c.y, c.z));
        let mut out = Vec::with_capacity(4 + rows.len() * 52 + 8);
        out.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        for (c, r) in rows {
            for v in [c.x, c.y, c.z] {
                out.extend_from_slice(&v.to_le_bytes());
            }
            out.extend_from_slice(&r.generation.to_le_bytes());
            out.extend_from_slice(&r.offset.to_le_bytes());
            out.extend_from_slice(&r.len.to_le_bytes());
            out.extend_from_slice(&r.checksum.to_le_bytes());
            out.extend_from_slice(&r.version.to_le_bytes());
            out.extend_from_slice(&r.resident_bytes.to_le_bytes());
        }
        let mut h: u64 = 0xcbf29ce484222325;
        for b in &out {
            h = (h ^ *b as u64).wrapping_mul(0x100000001b3);
        }
        out.extend_from_slice(&h.to_le_bytes());
        Some(out)
    }
}
impl From<HashMap<IVec3, Record>> for RegionIndex {
    fn from(records: HashMap<IVec3, Record>) -> Self {
        let mut index = Self::default();
        for (c, r) in records {
            index.insert(c, r);
        }
        index
    }
}
#[derive(Clone)]
pub struct DiskChunk {
    pub chunk: Arc<ChunkData>,
    pub water: Arc<HashMap<IVec3, u8>>,
}
#[derive(Clone)]
pub struct RegionView {
    pub root: Arc<PathBuf>,
    pub records: Arc<RegionIndex>,
    cache: Arc<read_cache::SharedCache>,
    error: Arc<Mutex<Option<String>>>,
    store: Arc<maintenance::Store>,
    /// Disk timing readout; measurement only, never read by simulation.
    io: Arc<Mutex<IoStats>>,
}
const IO_RING: usize = 128;
/// Region file read/write counters with the last 128 durations per direction.
#[derive(Default)]
pub struct IoStats {
    pub reads: u64,
    pub writes: u64,
    pub read_bytes: u64,
    pub write_bytes: u64,
    read_ms: VecDeque<f64>,
    write_ms: VecDeque<f64>,
}
/// Result of a scratch-store save round trip (measurement only).
#[derive(Clone, Copy, Debug, Default)]
pub struct SaveRoundTrip {
    pub chunks: u64,
    pub bytes: u64,
    pub hash_before: u64,
    pub hash_after: u64,
    pub io: IoReport,
}
/// Snapshot of `IoStats` with p50/p95 durations in milliseconds.
#[derive(Clone, Copy, Debug, Default)]
pub struct IoReport {
    pub reads: u64,
    pub writes: u64,
    pub read_bytes: u64,
    pub write_bytes: u64,
    pub read_ms_p50: f64,
    pub read_ms_p95: f64,
    pub write_ms_p50: f64,
    pub write_ms_p95: f64,
}
fn ring_push(ring: &mut VecDeque<f64>, ms: f64) {
    if ring.len() >= IO_RING {
        ring.pop_front();
    }
    ring.push_back(ms);
}
fn ring_quantile(ring: &VecDeque<f64>, q: f64) -> f64 {
    if ring.is_empty() {
        return 0.0;
    }
    let mut v: Vec<f64> = ring.iter().copied().collect();
    v.sort_by(|a, b| a.total_cmp(b));
    let i = ((v.len() - 1) as f64 * q).round() as usize;
    v.get(i.min(v.len() - 1)).copied().unwrap_or(0.0)
}
impl IoStats {
    fn record_read(&mut self, bytes: usize, elapsed: Duration) {
        self.reads += 1;
        self.read_bytes += bytes as u64;
        ring_push(&mut self.read_ms, elapsed.as_secs_f64() * 1000.0);
    }
    fn record_write(&mut self, bytes: usize, elapsed: Duration) {
        self.writes += 1;
        self.write_bytes += bytes as u64;
        ring_push(&mut self.write_ms, elapsed.as_secs_f64() * 1000.0);
    }
    pub fn report(&self) -> IoReport {
        IoReport {
            reads: self.reads,
            writes: self.writes,
            read_bytes: self.read_bytes,
            write_bytes: self.write_bytes,
            read_ms_p50: ring_quantile(&self.read_ms, 0.5),
            read_ms_p95: ring_quantile(&self.read_ms, 0.95),
            write_ms_p50: ring_quantile(&self.write_ms, 0.5),
            write_ms_p95: ring_quantile(&self.write_ms, 0.95),
        }
    }
}
fn record_io(io: &Mutex<IoStats>, f: impl FnOnce(&mut IoStats)) {
    f(&mut io.lock().unwrap_or_else(|p| p.into_inner()));
}
#[cfg(test)]
mod backlog_tests;
mod maintenance;
mod read_cache;
pub(super) use maintenance::CheckpointEdits;
pub(super) use maintenance::ReclaimStats;
pub(super) fn checkpoint_id() -> u64 {
    maintenance::unique_id()
}
fn chunk_bytes(chunk: &ChunkData) -> usize {
    size_of::<ChunkData>() + VOXELS * size_of::<BlockId>() + chunk.light.allocated_bytes()
        + chunk.torches.capacity() * (size_of::<IVec3>() + 1) * 2
}
fn disk_bytes(data: &DiskChunk) -> usize {
    chunk_bytes(&data.chunk) + data.water.capacity() * (std::mem::size_of::<(IVec3, u8)>() + 1) * 2
}
fn checksum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |h, &b| {
        (h ^ b as u64).wrapping_mul(0x100000001b3)
    })
}
fn region_path(root: &Path, c: IVec3, generation: u64) -> PathBuf {
    if generation != 0 {
        return root.join(format!(
            "r.{}.{}.{}.{}.vxr",
            c.x.div_euclid(8),
            c.y.div_euclid(8),
            c.z.div_euclid(8),
            generation
        ));
    }
    root.join(format!(
        "r.{}.{}.{}.vxr",
        c.x.div_euclid(8),
        c.y.div_euclid(8),
        c.z.div_euclid(8)
    ))
}
fn put(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}
fn take(input: &mut &[u8]) -> Result<u32> {
    ensure!(input.len() >= 4, "Truncated region record");
    let v = u32::from_le_bytes(input[..4].try_into()?);
    *input = &input[4..];
    Ok(v)
}
/// LEB128: runs, materials and light levels are small, so most take one or two
/// bytes instead of four. VXREG001 spent 8 bytes on every run.
fn put_varint(out: &mut Vec<u8>, mut value: u32) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}
fn take_varint(input: &mut &[u8]) -> Result<u32> {
    let mut value = 0u32;
    for (i, &byte) in input.iter().enumerate().take(5) {
        value |= u32::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            *input = &input[i + 1..];
            return Ok(value);
        }
    }
    anyhow::bail!("Truncated region varint")
}
fn put_runs<T: Copy + PartialEq>(out: &mut Vec<u8>, values: impl Iterator<Item = T>, raw: impl Fn(T) -> u32) {
    let mut values = values.peekable();
    while let Some(value) = values.next() {
        let mut count = 1;
        while values.next_if_eq(&value).is_some() {
            count += 1;
        }
        put_varint(out, count);
        put_varint(out, raw(value));
    }
}
fn encode(coord: IVec3, version: u64, data: &ChunkData, water: &HashMap<IVec3, u8>) -> Vec<u8> {
    let mut out = b"VXREG002".to_vec();
    for c in coord.to_array() {
        put(&mut out, c as u32);
    }
    out.extend_from_slice(&version.to_le_bytes());
    put_runs(&mut out, data.blocks.iter().copied(), BlockId::as_u32);
    put_runs(&mut out, data.light.packed(), u32::from);
    put_varint(&mut out, water.len() as u32);
    // Sorted so equal chunks encode to equal bytes and checksums, whatever the map's order.
    let mut cells: Vec<(u32, u8)> =
        water.iter().map(|(&p, &v)| (ChunkData::local_index(p.x, p.y, p.z) as u32, v)).collect();
    cells.sort_unstable();
    for (index, v) in cells {
        put_varint(&mut out, index);
        put_varint(&mut out, v as u32);
    }
    out
}
fn decode(coord: IVec3, record: &Record, bytes: &[u8]) -> Result<DiskChunk> {
    ensure!(
        bytes.len() >= 28 && matches!(&bytes[..8], b"VXREG001" | b"VXREG002"),
        "Invalid region version"
    );
    // Header fields are fixed u32s in both versions; the body is varints in 002.
    let body: fn(&mut &[u8]) -> Result<u32> = if &bytes[..8] == b"VXREG002" {
        take_varint
    } else {
        take
    };
    ensure!(
        checksum(bytes) == record.checksum,
        "Region checksum mismatch at {coord}"
    );
    let mut input = &bytes[8..];
    let found = IVec3::new(
        take(&mut input)? as i32,
        take(&mut input)? as i32,
        take(&mut input)? as i32,
    );
    ensure!(found == coord, "Region coordinate mismatch");
    let lo = take(&mut input)? as u64;
    let hi = take(&mut input)? as u64;
    ensure!(
        (lo | hi << 32) == record.version,
        "Region revision mismatch"
    );
    let mut blocks = Vec::with_capacity(VOXELS);
    let mut torches = HashSet::new();
    let origin = coord * CHUNK_SIZE;
    while blocks.len() < VOXELS {
        let offset = blocks.len();
        let n = body(&mut input)? as usize;
        let raw = body(&mut input)?;
        ensure!(n > 0 && n <= VOXELS - offset, "Invalid region block run");
        let b = BlockId::from_u32(raw);
        ensure!(b.as_u32() == raw, "Unknown region material");
        blocks.resize(offset + n, b);
        if b.is_light_source() {
            torches.extend((offset..offset + n).map(|i| origin + local_pos(i)));
        }
    }
    let mut light = Vec::with_capacity(VOXELS);
    while light.len() < VOXELS {
        let offset = light.len();
        let n = body(&mut input)? as usize;
        let v = body(&mut input)?;
        ensure!(
            n > 0 && n <= VOXELS - offset && v <= 255,
            "Invalid region light run"
        );
        light.resize(offset + n, v as u8);
    }
    let mut water = HashMap::new();
    let count = body(&mut input)? as usize;
    ensure!(count <= VOXELS, "Invalid region water count");
    for _ in 0..count {
        let i = body(&mut input)? as usize;
        let v = body(&mut input)?;
        ensure!(
            i < VOXELS && (1..8).contains(&v) && blocks[i] == BlockId::Water,
            "Invalid region water volume"
        );
        ensure!(
            water
                .insert(origin + local_pos(i), v as u8)
                .is_none(),
            "Duplicate region water volume"
        );
    }
    ensure!(input.is_empty(), "Unexpected region record data");
    Ok(DiskChunk {
        chunk: Arc::new(ChunkData {
            modified_bounds: Some((IVec3::ZERO, IVec3::splat(CHUNK_SIZE))),
            structural_bounds: Some((IVec3::ZERO, IVec3::splat(CHUNK_SIZE))),
            blocks: blocks
                .into_boxed_slice()
                .try_into()
                .map_err(|_| anyhow::anyhow!("Invalid block array"))?,
            light: engine_voxel::ChunkLight::from_packed(&light),
            torches,
        }),
        water: Arc::new(water),
    })
}
fn local_pos(i: usize) -> IVec3 {
    let i = i as i32;
    IVec3::new(
        i % CHUNK_SIZE,
        i / (CHUNK_SIZE * CHUNK_SIZE),
        (i / CHUNK_SIZE) % CHUNK_SIZE,
    )
}
impl RegionView {
    fn new(root: PathBuf) -> Self {
        let store = maintenance::Store::shared(&root);
        Self {
            root: Arc::new(root),
            records: Arc::default(),
            cache: Arc::default(),
            error: Arc::default(),
            store,
            io: Arc::default(),
        }
    }
    /// Region file read/write counts, bytes and p50/p95 durations.
    pub fn io_stats(&self) -> IoReport {
        self.io.lock().unwrap_or_else(|p| p.into_inner()).report()
    }
    pub fn error(&self) -> Option<String> {
        self.error.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
    pub(crate) fn probe_poison_error(&self) {
        let m = self.error.clone();
        let _ = std::thread::spawn(move || {
            let _g = m.lock();
            panic!("probe: poison region error mutex");
        })
        .join();
    }
    pub(crate) fn probe_report(&self, msg: &str) {
        self.report(msg);
    }
    pub(crate) fn error_poisoned(&self) -> bool {
        self.error.is_poisoned()
    }
    fn report(&self, e: impl std::fmt::Display) {
        *self.error.lock().unwrap_or_else(|p| p.into_inner()) = Some(e.to_string());
    }
    pub fn load(&self, coord: IVec3) -> Result<Option<DiskChunk>> {
        let Some(record) = self.records.get(&coord) else {
            return Ok(None);
        };
        let _claim = match self.cache.lookup(coord, record.version) {
            read_cache::Lookup::Hit(data) => return Ok(Some(data)),
            read_cache::Lookup::Claimed(claim) => claim,
        };
        let started = Instant::now();
        let result = (|| -> Result<DiskChunk> {
            ensure!(record.len as usize <= MAX_RECORD, "Oversized region record");
            let mut file = fs::File::open(region_path(&self.root, coord, record.generation))?;
            ensure!(
                record
                    .offset
                    .checked_add(record.len as u64)
                    .is_some_and(|end| end <= file.metadata().map(|m| m.len()).unwrap_or(0)),
                "Region extent exceeds file"
            );
            file.seek(SeekFrom::Start(record.offset))?;
            let mut bytes = vec![0; record.len as usize];
            file.read_exact(&mut bytes)?;
            decode(coord, record, &bytes)
        })();
        let elapsed = started.elapsed();
        if result.is_ok() {
            record_io(&self.io, |s| s.record_read(record.len as usize, elapsed));
        }
        match result {
            Ok(data) => {
                self.cache.lock().insert(
                    coord,
                    record.version,
                    data.clone(),
                    read_cache::byte_limit(),
                );
                Ok(Some(data))
            }
            Err(e) => {
                self.report(format!("Region read failed at {coord}: {e:#}"));
                Err(e)
            }
        }
    }
    pub fn session_name(&self) -> &str {
        self.root.file_name().and_then(|s| s.to_str()).unwrap_or("world")
    }
}
struct WriteJob {
    coord: IVec3,
    version: u64,
    chunk: Arc<ChunkData>,
    /// Shared handles to the live per-chunk maps; the worker copies the cells.
    water: Arc<super::WaterSnapshot>,
}
impl WriteJob {
    fn water_cells(&self) -> HashMap<IVec3, u8> {
        let min = self.coord * CHUNK_SIZE;
        self.water
            .in_box(min, min + IVec3::splat(CHUNK_SIZE))
            .map(|(&p, &v)| (p, v))
            .collect()
    }
}
enum Command {
    Write(WriteJob),
    Read(IVec3, RegionView),
}
enum Completion {
    Written(IVec3, u64, Result<Record>),
    Loaded(IVec3, u64, Result<Option<DiskChunk>>),
}
pub struct RegionStream {
    pub view: RegionView,
    pub(super) instance_id: u64,
    dirty: HashMap<IVec3, u64>,
    modified: HashMap<IVec3, Instant>,
    write_queue: VecDeque<IVec3>,
    write_queued: HashSet<IVec3>,
    pending: HashMap<IVec3, u64>,
    reading: HashSet<IVec3>,
    // Source-only renderer interest. Loading these records never wakes physics.
    pub(super) visual_interest: HashSet<IVec3>,
    // Exact ordered source input; derived state only, never persisted.
    visual_interest_input: Option<Box<[IVec3]>>,
    next_version: u64,
    tx: mpsc::SyncSender<Command>,
    rx: mpsc::Receiver<Completion>,
    last_plan: Option<(IVec3, i32, usize, usize)>,
    read_plan: VecDeque<IVec3>,
    last_eviction: Option<(IVec3, i32, usize, usize, usize)>,
    retry_after: Instant,
    force_writeback: bool,
    simulation_writeback: bool,
    restart_after: Instant,
    /// Worldgen chunks made resident for an edit, not yet stored or dirty.
    pub(super) generated: HashSet<IVec3>,
    /// Consecutive failed writebacks; drives backoff and the status line.
    write_failures: u32,
    write_retry_after: Instant,
    backlog_reported: bool,
    #[cfg(test)]
    dirty_ceiling_override: Option<usize>,
}
/// Delay before the next writeback after `failures` consecutive failures.
fn write_backoff(failures: u32) -> Duration {
    Duration::from_secs(2u64 << failures.saturating_sub(1).min(5))
}
/// Dirty chunks cannot be evicted, so new chunks stop becoming resident for
/// edits past four resident budgets (256 MiB by default) of unwritten data.
fn dirty_ceiling_chunks() -> usize {
    (edited_budget_mib() * 4 * 1024 * 1024 / EDITED_CHUNK_RESERVATION).max(64)
}
const EDITED_CHUNK_RESERVATION: usize =
    VOXELS * size_of::<BlockId>() + engine_voxel::ChunkLight::BYTE_CAP + 1024;
fn io_worker(view: &RegionView) -> (mpsc::SyncSender<Command>, mpsc::Receiver<Completion>) {
    let (tx, commands) = mpsc::sync_channel::<Command>(IO_CAPACITY);
    let (done, rx) = mpsc::sync_channel(IO_CAPACITY);
    let root = Arc::clone(&view.root);
    let store = Arc::clone(&view.store);
    let io = Arc::clone(&view.io);
    if let Err(e) = std::thread::Builder::new()
        .name("world-region-io".into())
        .spawn(move || {
            let mut queued = VecDeque::new();
            let mut reads = 0;
            loop {
                if queued.is_empty() {
                    match commands.recv() {
                        Ok(c) => queued.push_back(c),
                        Err(_) => break,
                    }
                }
                while queued.len() < IO_CAPACITY {
                    match commands.try_recv() {
                        Ok(c) => queued.push_back(c),
                        Err(_) => break,
                    }
                }
                // Serve terrain demand ahead of queued writeback. Four reads then
                // one write prevents dirty chunks from starving under continuous flight.
                let prefer_write = reads >= 4;
                let index = queued
                    .iter()
                    .position(|c| {
                        matches!(
                            (prefer_write, c),
                            (true, Command::Write(_)) | (false, Command::Read(..))
                        )
                    })
                    .unwrap_or(0);
                let Some(command) = queued.remove(index) else {
                    continue;
                };
                let result = match command {
                    Command::Write(first) => {
                        reads = 0;
                        // Group commit: append up to WRITE_BATCH_MAX queued writes, then sync each
                        // touched region file once before any completion is reported.
                        let mut jobs = vec![first];
                        let mut i = 0;
                        while i < queued.len() && jobs.len() < WRITE_BATCH_MAX {
                            if matches!(queued[i], Command::Write(_)) {
                                if let Some(Command::Write(j)) = queued.remove(i) {
                                    jobs.push(j);
                                }
                            } else {
                                i += 1;
                            }
                        }
                        let mut results: Vec<Result<Record>> = jobs
                            .iter()
                            .map(|job| {
                                let started = Instant::now();
                                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    write_record_inner(&root, &store, job, false)
                                }))
                                .unwrap_or_else(|_| Err(anyhow::anyhow!("Region write job panicked")));
                                if let Ok(record) = &result {
                                    let elapsed = started.elapsed();
                                    record_io(&io, |s| s.record_write(record.len as usize, elapsed));
                                }
                                result
                            })
                            .collect();
                        let mut synced: HashMap<std::path::PathBuf, bool> = HashMap::new();
                        for (job, result) in jobs.iter().zip(results.iter_mut()) {
                            let Ok(record) = result else { continue };
                            let path = region_path(&root, job.coord, record.generation);
                            let ok = *synced.entry(path.clone()).or_insert_with(|| {
                                OpenOptions::new()
                                    .append(true)
                                    .open(&path)
                                    .and_then(|f| f.sync_data())
                                    .is_ok()
                            });
                            if !ok {
                                *result = Err(anyhow::anyhow!("Region sync failed"));
                            }
                        }
                        let mut closed = false;
                        for (job, result) in jobs.iter().zip(results) {
                            if done
                                .send(Completion::Written(job.coord, job.version, result))
                                .is_err()
                            {
                                closed = true;
                                break;
                            }
                        }
                        if closed {
                            break;
                        }
                        continue;
                    }
                    Command::Read(coord, view) => {
                        reads += 1;
                        let version = view.records.get(&coord).map_or(0, |r| r.version);
                        let result = if view.records.get(&coord).is_none() {
                            Err(anyhow::anyhow!("Region record is missing"))
                        } else {
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                view.load(coord)
                            }))
                            .unwrap_or_else(|_| Err(anyhow::anyhow!("Region read job panicked")))
                        };
                        Completion::Loaded(coord, version, result)
                    }
                };
                if done.send(result).is_err() {
                    break;
                }
            }
        })
    {
        view.report(format!("Cannot start region worker: {e}"));
    }
    (tx, rx)
}
/// Upper bound on writes grouped under one sync pass.
const WRITE_BATCH_MAX: usize = 256;
pub fn write_batch_max() -> usize { WRITE_BATCH_MAX }
fn write_record(root: &Path, store: &maintenance::Store, job: &WriteJob) -> Result<Record> {
    write_record_inner(root, store, job, true)
}
fn write_record_inner(
    root: &Path,
    store: &maintenance::Store,
    job: &WriteJob,
    sync: bool,
) -> Result<Record> {
    let water = job.water_cells();
    let bytes = encode(job.coord, job.version, &job.chunk, &water);
    let _gate = store.writer.lock().unwrap_or_else(|e| e.into_inner());
    store.ensure_owner(root)?;
    ensure!(
        bytes.len() <= MAX_RECORD,
        "Region record exceeds size limit"
    );
    let generation = store.write_generation(job.coord);
    let pin = store.pin(job.coord, generation);
    let region = region_path(root, job.coord, generation);
    let mut file = OpenOptions::new().create(true).append(true).open(region)?;
    let offset = file.metadata()?.len();
    file.write_all(&bytes)?;
    if sync {
        file.sync_data()?;
    }
    Ok(Record {
        pin: Some(pin),
        generation,
        offset,
        len: bytes.len() as u32,
        checksum: checksum(&bytes),
        version: job.version,
        resident_bytes: (chunk_bytes(&job.chunk)
            + water.capacity() * (std::mem::size_of::<(IVec3, u8)>() + 1) * 2)
            as u32,
    })
}
impl RegionStream {
    pub(super) fn terrain_version(&self, c: IVec3) -> Option<u64> {
        self.dirty.get(&c).copied().or_else(|| self.view.records.get(&c).map(|record| record.version))
    }

    pub fn new() -> Self {
        Self::new_in(&super::storage::save_directory())
    }

    pub(crate) fn new_in(directory: &Path) -> Self {
        let id = format!(
            "world-{}-{}-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
            std::process::id(),
            SESSION_COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        Self::open(
            directory.join("regions").join(id),
            HashMap::new(),
        )
    }
    pub fn open(root: PathBuf, mut records: HashMap<IVec3, Record>) -> Self {
        let next_version = records
            .values()
            .map(|r| r.version)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let mut view = RegionView::new(root);
        {
            let _gate = view.store.writer.lock().unwrap_or_else(|e| e.into_inner());
            for (&c, r) in &mut records {
                r.pin = Some(view.store.pin(c, r.generation));
            }
        }
        view.records = Arc::new(records.into());
        let (tx, rx) = io_worker(&view);
        Self {
            view,
            instance_id: checkpoint_id(),
            dirty: HashMap::new(),
            modified: HashMap::new(),
            write_queue: VecDeque::new(),
            write_queued: HashSet::new(),
            pending: HashMap::new(),
            reading: HashSet::new(),
            visual_interest: HashSet::new(),
            visual_interest_input: None,
            next_version,
            tx,
            rx,
            last_plan: None,
            last_eviction: None,
            read_plan: VecDeque::new(),
            retry_after: Instant::now(),
            force_writeback: false,
            simulation_writeback: false,
            restart_after: Instant::now(),
            generated: HashSet::new(),
            write_failures: 0,
            write_retry_after: Instant::now(),
            backlog_reported: false,
            #[cfg(test)]
            dirty_ceiling_override: None,
        }
    }
    pub fn mark_dirty(&mut self, c: IVec3) {
        if self.write_queued.insert(c) {
            self.write_queue.push_back(c);
        }
        self.dirty.insert(c, self.next_version);
        self.modified.entry(c).or_insert_with(Instant::now);
        self.next_version = self.next_version.wrapping_add(1);
    }

    /// Content version for derived navigation. A writeback preserves this version.
    pub(crate) fn source_version(&self, c: IVec3) -> Option<u64> {
        self.dirty.get(&c).copied().or_else(|| self.view.records.get(&c).map(|r| r.version))
    }
    pub fn dirty_count(&self) -> usize { self.dirty.len() }
    pub fn pending(&self) -> usize {
        self.pending.len() + self.reading.len()
    }
    pub fn dirty_limit(&self) -> usize { self.dirty_ceiling() }
    /// Read-only integers for the `region_state` engine op: write queue and failure counters.
    pub(crate) fn observe_state(&self) -> serde_json::Value {
        serde_json::json!({
            "dirty": self.dirty.len(),
            "dirty_limit": self.dirty_ceiling(),
            "backlog_full": self.backlog_full(),
            "pending": self.pending(),
            "write_queue": self.write_queue.len(),
            "write_failures": self.write_failures as u64,
            "next_version": self.next_version,
        })
    }
    fn dirty_ceiling(&self) -> usize {
        #[cfg(test)]
        if let Some(limit) = self.dirty_ceiling_override {
            return limit;
        }
        dirty_ceiling_chunks()
    }
    /// Whether unwritten edits have reached the hard ceiling.
    pub fn backlog_full(&self) -> bool {
        self.dirty.len() >= self.dirty_ceiling()
    }
    #[cfg(feature = "multiplayer")]
    pub(crate) fn is_dirty(&self, coord: IVec3) -> bool { self.dirty.contains_key(&coord) }
    #[cfg(feature = "multiplayer")]
    pub(crate) fn can_admit_replica(&self, additional: usize) -> bool {
        additional == 0 || self.dirty.len().saturating_add(additional) <= self.dirty_ceiling()
    }
}
impl World {
    pub fn set_visual_region_interest(&mut self, sources: &[IVec3]) {
        if self.regions.visual_interest_input.as_deref() == Some(sources) { return; }
        let mut wanted = HashSet::new();
        for &q in sources {
            for y in -1..=1 { for z in -1..=1 { for x in -1..=1 {
                if let (Some(px),Some(py),Some(pz)) = (q.x.checked_add(x),q.y.checked_add(y),q.z.checked_add(z)) {
                    wanted.insert(IVec3::new(px,py,pz));
                }
            }}}
        }
        if self.regions.visual_interest != wanted {
            self.regions.visual_interest = wanted;
            self.regions.last_plan = None;
            self.regions.last_eviction = None;
            self.snapshot_revision = u64::MAX;
        }
        self.regions.visual_interest_input = Some(sources.into());
    }

    pub fn snapshot_near(&mut self, center: IVec3, radius: i32) -> super::WorldSnapshot {
        self.stream_regions(center, radius);
        if self.snapshot_revision == u64::MAX
            || self.snapshot_range != Some((center, radius))
            || self.snapshot_cache.cfg != self.sample_config()
        {
            let chunks: crate::fast_hash::FastMap<_, _> = self
                .chunks
                .iter()
                .filter(|(c, _)| {
                    c.x.abs_diff(center.x).max(c.z.abs_diff(center.z)) <= (radius + 1) as u32
                        || self.regions.visual_interest.contains(*c)
                })
                .map(|(&c, v)| (c, Arc::clone(v)))
                .collect();
            self.snapshot_cache = super::WorldSnapshot {
                ca_view: self.ca_view.clone(),
                water_levels: Arc::new(self.water_levels.snapshot(chunks.keys().copied())
                    .with_precision(&self.environment.water_deficit)
                    .with_ca(self.ca_view.as_deref(), engine_core::environment::cell_volume(self.voxel_scale))),
                chunks: chunks.into(),
                regions: self.regions.view.clone(),
                cfg: self.sample_config(),
            };
            self.snapshot_revision = self.revision;
            self.snapshot_range = Some((center, radius));
        }
        // Keep region metadata fresh without copying unchanged local voxel or
        // water maps. Otherwise a stationary renderer pins obsolete far-region
        // generations indefinitely while distant simulation keeps publishing.
        if !Arc::ptr_eq(
            &self.snapshot_cache.regions.records,
            &self.regions.view.records,
        ) {
            self.snapshot_cache.regions = self.regions.view.clone();
        }
        self.snapshot_cache.ca_view = self.ca_view.clone();
        self.snapshot_cache.clone()
    }
    pub fn edited_resident_bytes(&self) -> usize {
        self.chunks.allocation_bytes()
            + self.water_levels.capacity() * (std::mem::size_of::<(IVec3, u8)>() + 1) * 2
    }
    /// Per-chunk voxel bytes (same sum as `ring_chunk_memory`) and whether every
    /// cell holds one block, over the ring that the headless memory step walks.
    pub(crate) fn resident_chunk_stats(&self, centre: IVec3, radius: u8) -> Vec<(u64, bool)> {
        let r = i32::from(radius.min(8));
        let mut out = Vec::with_capacity(((2 * r + 1) * (2 * r + 1) * 3) as usize);
        for z in -r..=r { for x in -r..=r { for y in -1..=1 {
            let c = centre + IVec3::new(x, y, z);
            let mut bytes = self.water_levels.chunk_heap_bytes(c) as u64;
            let single = if let Some(chunk) = self.chunks.get(&c) {
                bytes += super::edited_chunk_heap_bytes(chunk) as u64;
                chunk.blocks.first().is_some_and(|b0| chunk.blocks.iter().all(|b| b == b0))
            } else {
                let base = c * CHUNK_SIZE;
                let first = self.get(base);
                let mut same = true;
                'cells: for ly in 0..CHUNK_SIZE { for lz in 0..CHUNK_SIZE { for lx in 0..CHUNK_SIZE {
                    if self.get(base + IVec3::new(lx, ly, lz)) != first { same = false; break 'cells; }
                } } }
                same
            };
            out.push((bytes, single));
        } } }
        out
    }
    /// Writes the resident edited chunks within `radius` of `centre` to a scratch
    /// region store at `root` with the production writer, reads each back through
    /// the production reader and hashes blocks plus water before and after.
    /// The live save directory and the record format are untouched.
    pub(crate) fn measure_save_round_trip(&self, root: &Path, centre: IVec3, radius: u8) -> Result<SaveRoundTrip> {
        fn mix(h: u64, c: IVec3, blocks: &[BlockId], water: &HashMap<IVec3, u8>) -> u64 {
            let mut cells: Vec<(i32, i32, i32, u8)> = water.iter().map(|(p, v)| (p.x, p.y, p.z, *v)).collect();
            cells.sort_unstable();
            let mut h = h;
            let mut eat = |x: u64| { h = (h ^ x).wrapping_mul(0x0000_0100_0000_01b3); };
            eat(c.x as u32 as u64); eat(c.y as u32 as u64); eat(c.z as u32 as u64);
            for b in blocks { eat(*b as u8 as u64); }
            for (x, y, z, v) in cells { eat(x as u32 as u64); eat(y as u32 as u64); eat(z as u32 as u64); eat(u64::from(v)); }
            h
        }
        let r = u32::from(radius.min(16));
        let mut coords: Vec<IVec3> = self.chunks.iter().map(|(&c, _)| c)
            .filter(|c| c.x.abs_diff(centre.x).max(c.z.abs_diff(centre.z)) <= r)
            .collect();
        coords.sort_unstable_by_key(|c| (c.x, c.y, c.z));
        coords.truncate(4096);
        let _ = fs::remove_dir_all(root);
        let mut view = RegionView::new(root.to_path_buf());
        let water = Arc::new(self.water_levels.snapshot(coords.iter().copied()));
        let (mut before, mut after) = (0xcbf2_9ce4_8422_2325u64, 0xcbf2_9ce4_8422_2325u64);
        let mut bytes = 0u64;
        for (i, &c) in coords.iter().enumerate() {
            let Some(chunk) = self.chunks.get(&c).cloned() else { continue };
            let job = WriteJob { coord: c, version: i as u64 + 1, chunk, water: Arc::clone(&water) };
            before = mix(before, c, &job.chunk.blocks[..], &job.water_cells());
            let started = Instant::now();
            let record = write_record(&view.root, &view.store, &job)?;
            record_io(&view.io, |s| s.record_write(record.len as usize, started.elapsed()));
            bytes += u64::from(record.len);
            Arc::make_mut(&mut view.records).insert(c, record);
        }
        for &c in &coords {
            let data = view.load(c)?.ok_or_else(|| anyhow::anyhow!("Scratch record missing at {c}"))?;
            after = mix(after, c, &data.chunk.blocks[..], &data.water);
        }
        Ok(SaveRoundTrip { chunks: view.records.len() as u64, bytes, hash_before: before, hash_after: after, io: view.io_stats() })
    }
    fn evict_edited_chunk(&mut self, c: IVec3) {
        if let (Some(chunk), Some(record)) = (self.chunks.get(&c), self.regions.view.records.get(&c)) {
            self.factory.archive_thermal_contacts(c, record.version, chunk);
        }
        self.chunks.remove(&c);
        self.water_levels.remove_chunk(c);

        self.invalidate_snapshot_at(c);
    }
    pub fn region_status(&self) -> String {
        format!(
            "Edited chunks: {} resident / {} stored; {} I/O pending; {} / {} dirty{}; {} failed writes; cache {:.1} / {} MiB; reclaimed {:.1} MiB{}",
            self.chunks.len(),
            self.regions.view.records.len(),
            self.regions.pending(),
            self.regions.dirty.len(),
            self.regions.dirty_ceiling(),
            if self.regions.backlog_full() { ", new edit chunks refused" } else { "" },
            self.regions.write_failures,
            self.edited_resident_bytes() as f64 / 1048576.0,
            edited_budget_mib(),
            self.regions.view.reclaimed_bytes() as f64 / 1048576.0,
            self.regions
                .view
                .error()
                .map(|e| format!("; {e}"))
                .unwrap_or_default()
        )
    }
    pub fn install_simulation_chunk(&mut self, c: IVec3, data: DiskChunk) {
        self.install_disk_chunk(c, data);
    }
    pub fn request_simulation_writeback(&mut self) {
        self.regions.simulation_writeback = true;
    }
    pub fn simulation_writeback_pending(&self) -> bool {
        !self.regions.dirty.is_empty()
    }
    fn install_disk_chunk(&mut self, c: IVec3, data: DiskChunk) {
        if self.chunks.contains_key(&c) {
            return;
        }
        let initial = self.generated_river_amounts(c,&data.chunk);
        debug_assert!(self.environment.can_encode(&initial));
        self.water_levels
            .extend(data.water.iter().map(|(&p, &v)| (p, v)));
        self.chunks.insert(c, data.chunk);
        self.install_river_amounts(&initial);
        if !self.regions.view.records.contains_key(&c) {
            self.regions.mark_dirty(c);
        }
        self.invalidate_snapshot_at(c);
    }
    pub(super) fn resident_edit(&mut self, c: IVec3) -> Result<()> {
        if self.chunks.contains_key(&c) {
            return Ok(());
        }
        // Refusing a new chunk keeps every existing unwritten edit resident
        // while memory stays bounded; edits to resident chunks still commit.
        if self.regions.backlog_full() {
            let message = format!(
                "Edit backlog full: {} unwritten chunks, {} failed writes",
                self.regions.dirty.len(),
                self.regions.write_failures
            );
            if !self.regions.backlog_reported {
                self.regions.backlog_reported = true;
                eprintln!("[regions] {message}");
            }
            anyhow::bail!(message);
        }
        self.regions.backlog_reported = false;
        if let Some(data) = self.regions.view.load(c)? {
            self.install_disk_chunk(c, data);
        } else {
            let generated = Arc::new(engine_worldgen::generate(&self.sample_config(), c));
            let initial = self.generated_river_amounts(c,&generated);
            anyhow::ensure!(self.environment.can_encode(&initial), "River precision capacity pending");
            self.chunks.insert(c, generated);
            self.install_river_amounts(&initial);
            self.regions.generated.insert(c);
            self.invalidate_snapshot_at(c);
        }
        Ok(())
    }
    pub fn stream_regions(&mut self, center: IVec3, radius: i32) {
        let started = Instant::now();
        for _ in 0..IO_CAPACITY {
            let result = match self.regions.rx.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.regions
                        .view
                        .report("Region worker stopped; unsaved edits remain resident");
                    if Instant::now() >= self.regions.restart_after {
                        let (tx, rx) = io_worker(&self.regions.view);
                        self.regions.tx = tx;
                        self.regions.rx = rx;
                        self.regions.pending.clear();
                        self.regions.reading.clear();
                        self.regions.last_plan = None;
                        self.regions.read_plan.clear();
                        self.regions.restart_after = Instant::now() + Duration::from_secs(5);
                    }
                    break;
                }
            };
            match result {
                Completion::Written(c, v, result) => {
                    self.regions.pending.remove(&c);
                    match result {
                        Ok(record) => {
                            if self.regions.view.records.get(&c).is_some_and(|current| current.version > record.version) {
                                continue;
                            }
                            Arc::make_mut(&mut self.regions.view.records).insert(c, record);
                            if self.regions.dirty.get(&c) == Some(&v) {
                                self.regions.dirty.remove(&c);
                                self.regions.modified.remove(&c);
                            } else {
                                self.regions.modified.insert(c, Instant::now());
                            }
                            self.regions.write_failures = 0;
                            self.invalidate_snapshot_at(c);
                        }
                        Err(e) => {
                            self.regions.write_failures = self.regions.write_failures.saturating_add(1);
                            let backoff = write_backoff(self.regions.write_failures);
                            self.regions.view.report(format!(
                                "Region write failed ({} in a row, retry in {} s): {e:#}",
                                self.regions.write_failures,
                                backoff.as_secs()
                            ));
                            self.regions.retry_after = Instant::now() + Duration::from_secs(2);
                            self.regions.write_retry_after = Instant::now() + backoff;
                        }
                    }
                }
                Completion::Loaded(c, v, result) => {
                    self.regions.reading.remove(&c);
                    if self
                        .regions
                        .view
                        .records
                        .get(&c)
                        .is_some_and(|r| r.version == v)
                        && !self.regions.dirty.contains_key(&c)
                        && (radius > 0 || self.regions.visual_interest.contains(&c))
                    {
                        match result {
                            Ok(Some(data)) => self.install_disk_chunk(c, data),
                            Err(_) => {
                                self.regions.read_plan.push_back(c);
                                self.regions.retry_after = Instant::now() + Duration::from_secs(2);
                            }
                            _ => {}
                        }
                    }
                }
            }
            if started.elapsed() > Duration::from_millis(2) {
                break;
            }
        }
        let simulation_pressure = std::mem::take(&mut self.regions.simulation_writeback);
        if Instant::now() >= self.regions.retry_after
            && Instant::now() >= self.regions.write_retry_after
        {
            let pressure = self.regions.force_writeback
                || simulation_pressure
                || self.edited_resident_bytes() > edited_budget_mib() * 1024 * 1024;
            // Round-robin admission examines at most 64 coordinates per frame.
            // Hot fronts no longer force a full-world allocation/distance sort.
            let slots = IO_CAPACITY.saturating_sub(self.regions.pending()).min(4);
            let mut dirty = Vec::with_capacity(slots);
            for _ in 0..self.regions.write_queue.len().min(64) {
                if dirty.len() >= slots {
                    break;
                }
                let Some(c) = self.regions.write_queue.pop_front() else {
                    break;
                };
                self.regions.write_queued.remove(&c);
                let Some(&v) = self.regions.dirty.get(&c) else {
                    continue;
                };
                self.regions.write_queue.push_back(c);
                self.regions.write_queued.insert(c);
                if !self.regions.pending.contains_key(&c)
                    && (pressure
                        || self
                            .regions
                            .modified
                            .get(&c)
                            .is_none_or(|t| t.elapsed() >= Duration::from_millis(750)))
                {
                    dirty.push((c, v));
                }
            }
            let water = Arc::new(self.water_levels.snapshot(dirty.iter().map(|(c, _)| *c)));
            for (c, v) in dirty {
                if self.regions.pending() >= IO_CAPACITY {
                    break;
                }
                let Some(chunk) = self.chunks.get(&c).cloned() else {
                    continue;
                };
                match self.regions.tx.try_send(Command::Write(WriteJob {
                    coord: c,
                    version: v,
                    chunk,
                    water: Arc::clone(&water),
                })) {
                    Ok(()) => {
                        self.regions.pending.insert(c, v);
                    }
                    Err(mpsc::TrySendError::Full(_)) => break,
                    Err(mpsc::TrySendError::Disconnected(_)) => {
                        self.regions
                            .view
                            .report("Region worker stopped; dirty chunks retained in memory");
                        break;
                    }
                }
            }
        }
        let byte_limit = edited_budget_mib() * 1024 * 1024;
        let max_resident = byte_limit / EDITED_CHUNK_RESERVATION;
        let eviction_plan = (
            if radius == 0 { IVec3::ZERO } else { center },
            radius,
            max_resident,
            self.chunks.len(),
            self.regions.dirty.len(),
        );
        if self.regions.last_eviction != Some(eviction_plan) {
            self.regions.last_eviction = Some(eviction_plan);
            let mut clean: Vec<_> = self
                .chunks
                .keys()
                .filter(|c| {
                    self.regions.view.records.contains_key(c)
                        && !self.regions.dirty.contains_key(c)
                        && !self.regions.pending.contains_key(c)
                })
                .copied()
                .collect();
            if radius > 0 {
                clean.sort_unstable_by_key(|c| {
                    std::cmp::Reverse((*c - center).as_i64vec3().length_squared())
                });
            }
            let mut bytes = self.edited_resident_bytes();
            let mut victims = HashSet::new();
            for c in clean {
                if self.regions.visual_interest.contains(&c) { continue; }
                let d = (c - center).abs();
                if radius > 0 && d.max_element() <= 2 {
                    continue;
                }
                if radius > 0 && d.x.max(d.z) <= radius + 2 && bytes <= byte_limit {
                    continue;
                }
                if let Some(chunk) = self.chunks.get(&c) {
                    bytes = bytes.saturating_sub(chunk_bytes(chunk));
                }
                victims.insert(c);
                if victims.len() >= 32 {
                    break;
                }
            }
            if !victims.is_empty() {
                for c in victims {
                    self.evict_edited_chunk(c);
                }
                // A bounded sweep must continue next frame if more clean
                // entries remain outside the streaming window.
                self.regions.last_eviction = None;
            }
        }
        // Zero radius permits only explicit nearby structure interest: finish
        // saving and evict clean sources without reading surface columns below.
        if radius == 0 && self.regions.visual_interest.is_empty() {
            self.regions.read_plan.clear();
            self.regions.last_plan = None;
            return;
        }
        let plan = (
            center,
            radius,
            max_resident,
            self.regions.view.records.len(),
        );
        if self.regions.last_plan != Some(plan) {
            let mut wanted: Vec<_> = self
                .regions
                .view
                .records
                .nearby(center, radius + 1)
                .filter(|_| radius > 0)
                .chain(self.regions.visual_interest.iter())
                .filter(|c| self.regions.view.records.contains_key(c) && !self.chunks.contains_key(c))
                .copied()
                .collect();
            wanted.sort_unstable_by_key(|c| (c.x,c.y,c.z));
            wanted.dedup();
            wanted.sort_unstable_by_key(|c| (*c - center).as_i64vec3().length_squared());
            self.regions.read_plan = wanted.into();
            self.regions.last_plan = Some(plan);
        }
        for _ in 0..4 {
            if self.regions.pending() >= IO_CAPACITY {
                break;
            }
            if Instant::now() < self.regions.retry_after {
                break;
            }
            let Some(c) = self.regions.read_plan.pop_front() else {
                break;
            };
            if self.chunks.contains_key(&c) || self.regions.reading.contains(&c) {
                continue;
            }
            let Some(record) = self.regions.view.records.get(&c) else {
                continue;
            };
            let incoming = record.resident_bytes as usize;
            let read_reserved = self
                .regions
                .reading
                .iter()
                .filter_map(|c| self.regions.view.records.get(c))
                .map(|r| r.resident_bytes as usize)
                .sum::<usize>();
            let mut fits = true;
            while self.edited_resident_bytes() + read_reserved + incoming > byte_limit {
                let victim = self
                    .chunks
                    .keys()
                    .filter(|p| {
                        !self.regions.dirty.contains_key(p)
                            && !self.regions.visual_interest.contains(*p)
                            && !self.regions.pending.contains_key(p)
                            && self.regions.view.records.contains_key(p)
                            && (**p - center).abs().max_element() > 2
                    })
                    .max_by_key(|p| (**p - center).as_i64vec3().length_squared())
                    .copied();
                if let Some(v) = victim.filter(|v| {
                    (*v - center).as_i64vec3().length_squared()
                        > (c - center).as_i64vec3().length_squared()
                }) {
                    self.evict_edited_chunk(v);
                } else {
                    self.regions.read_plan.push_front(c);
                    fits = false;
                    break;
                }
            }
            if !fits {
                break;
            }
            if self.chunks.contains_key(&c) || self.regions.reading.contains(&c) {
                continue;
            }
            match self
                .regions
                .tx
                .try_send(Command::Read(c, self.regions.view.clone()))
            {
                Ok(()) => {
                    self.regions.reading.insert(c);
                }
                Err(mpsc::TrySendError::Full(_)) => {
                    self.regions.read_plan.push_front(c);
                    break;
                }
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    self.regions.view.report("Region worker stopped");
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod encoding {
    use super::*;
    use crate::fluid::VoxelScalePreset;
    use crate::world::{World, WorldType};

    #[test]
    fn visual_source_interest_loads_cold_edits_without_waking_physics() {
        let root=std::env::temp_dir().join(format!("voxel-visual-regions-{}-{}",std::process::id(),checkpoint_id()));
        let mut writer=World::with_seed(WorldType::Superflat,VoxelScalePreset::OneMeter,7);
        writer.regions=RegionStream::open(root.clone(),HashMap::new());
        let p=IVec3::new(3205,70,-3195);let q=crate::world::chunk_coord_from_world_block(p);
        writer.set_water_volume(p,3);writer.request_simulation_writeback();
        let deadline=Instant::now()+Duration::from_secs(5);
        while !writer.regions.view.records.contains_key(&q) {
            assert!(Instant::now()<deadline,"region write timeout");
            writer.stream_regions(q,1);std::thread::sleep(Duration::from_millis(2));
        }
        let records=HashMap::from([(q,writer.regions.view.records.get(&q).unwrap().clone())]);
        let mut reader=World::with_seed(WorldType::Superflat,VoxelScalePreset::OneMeter,7);
        reader.regions=RegionStream::open(root,records);
        let activity=(reader.activity.chunks(),reader.activity.pending());
        reader.set_visual_region_interest(&[q]);
        let deadline=Instant::now()+Duration::from_secs(5);
        while !reader.chunks.contains_key(&q) {
            assert!(Instant::now()<deadline,"visual source read timeout");
            reader.stream_regions(IVec3::ZERO,1);std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(reader.water_volume(p),3);
        let snapshot=reader.snapshot_near(IVec3::ZERO,1);
        assert!(snapshot.chunks.contains_key(&q),"near snapshots must include the explicitly requested source halo");
        assert_eq!((reader.activity.chunks(),reader.activity.pending()),activity,"read-only renderer source loading must not seed simulation");
        reader.set_visual_region_interest(&[]);reader.stream_regions(IVec3::ZERO,1);
        assert!(!reader.chunks.contains_key(&q),"releasing source interest must allow ordinary budget eviction");
    }

    fn record(bytes: &[u8], version: u64) -> Record {
        Record {
            pin: None,
            generation: 0,
            offset: 0,
            len: bytes.len() as u32,
            checksum: checksum(bytes),
            version,
            resident_bytes: 0,
        }
    }

    #[test]
    fn decode_survives_seeded_garbage_and_mutations() {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let (coord, data, water) = sample_chunk();
        let valid = encode(coord, 1, &data, &water);
        for round in 0..300usize {
            let mut bytes = if round % 3 == 0 {
                (0..(next() % 96) as usize).map(|_| next() as u8).collect::<Vec<u8>>()
            } else {
                let mut b = valid.clone();
                for _ in 0..1 + next() % 4 {
                    let at = (next() as usize) % b.len();
                    b[at] = next() as u8;
                }
                b.truncate((next() as usize) % (b.len() + 1));
                b
            };
            if round % 7 == 0 && bytes.len() >= 8 {
                bytes[..8].copy_from_slice(&valid[..8]);
            }
            for version in [0u64, 1] {
                let _ = decode(coord, &record(&bytes, version), &bytes);
            }
        }
    }

    /// The pre-varint writer, kept to prove old saves still load.
    fn encode_v1(
        coord: IVec3,
        version: u64,
        data: &ChunkData,
        water: &HashMap<IVec3, u8>,
    ) -> Vec<u8> {
        let mut out = b"VXREG001".to_vec();
        for c in coord.to_array() {
            put(&mut out, c as u32);
        }
        out.extend_from_slice(&version.to_le_bytes());
        let mut runs = |values: Vec<u32>| {
            let mut i = 0;
            while i < values.len() {
                let start = i;
                while i < values.len() && values[i] == values[start] {
                    i += 1;
                }
                put(&mut out, (i - start) as u32);
                put(&mut out, values[start]);
            }
        };
        runs(data.blocks.iter().map(|b| b.as_u32()).collect());
        runs(data.light.packed().map(u32::from).collect());
        put(&mut out, water.len() as u32);
        for (&p, &v) in water {
            put(&mut out, ChunkData::local_index(p.x, p.y, p.z) as u32);
            put(&mut out, v as u32);
        }
        out
    }

    fn sample_chunk() -> (IVec3, ChunkData, HashMap<IVec3, u8>) {
        let cfg = World::with_seed(WorldType::Hills, VoxelScalePreset::OneMeter, 7).sample_config();
        let coord = IVec3::new(1, 1, -2);
        let mut data = engine_worldgen::generate(&cfg, coord);
        let mut water = HashMap::new();
        for i in 0..VOXELS {
            assert!(data.light.set(i, (i % 300 / 20) as u8));
        }
        let i = ChunkData::local_index(3, 4, 5);
        data.blocks[i] = BlockId::Water;
        water.insert(coord * CHUNK_SIZE + local_pos(i), 5);
        (coord, data, water)
    }

    fn assert_same(decoded: &DiskChunk, data: &ChunkData, water: &HashMap<IVec3, u8>) {
        assert!(decoded.chunk.blocks[..] == data.blocks[..]);
        assert_eq!(decoded.chunk.light, data.light);
        assert_eq!(*decoded.water, *water);
    }

    #[test]
    fn varint_records_round_trip_and_v1_still_loads() {
        let (coord, data, water) = sample_chunk();
        let v2 = encode(coord, 9, &data, &water);
        assert_same(&decode(coord, &record(&v2, 9), &v2).unwrap(), &data, &water);
        let v1 = encode_v1(coord, 9, &data, &water);
        assert_same(&decode(coord, &record(&v1, 9), &v1).unwrap(), &data, &water);
        assert!(
            v2.len() * 3 < v1.len(),
            "v2 {} bytes vs v1 {}",
            v2.len(),
            v1.len()
        );
        // Truncation anywhere must fail cleanly instead of panicking.
        for cut in [9, 40, v2.len() / 2, v2.len() - 1] {
            let short = &v2[..cut];
            assert!(decode(coord, &record(short, 9), short).is_err());
        }
    }

    #[test]
    fn varints_cover_the_full_u32_range() {
        for value in [0, 1, 127, 128, 16_383, 16_384, 32_768, u32::MAX] {
            let mut out = Vec::new();
            put_varint(&mut out, value);
            let mut input = &out[..];
            assert_eq!(take_varint(&mut input).unwrap(), value);
            assert!(input.is_empty());
        }
    }

    #[test]
    #[ignore]
    fn region_record_sizes() {
        let cfg = World::with_seed(WorldType::Hills, VoxelScalePreset::OneMeter, 7).sample_config();
        let (mut v1, mut v2, mut chunks) = (0usize, 0usize, 0usize);
        for x in -3..3 {
            for z in -3..3 {
                for y in 0..3 {
                    let c = IVec3::new(x, y, z);
                    let data = engine_worldgen::generate(&cfg, c);
                    v1 += encode_v1(c, 1, &data, &HashMap::new()).len();
                    v2 += encode(c, 1, &data, &HashMap::new()).len();
                    chunks += 1;
                }
            }
        }
        let kib = |b: usize| b as f64 / chunks as f64 / 1024.0;
        println!(
            "{chunks} chunks: v1 {:.2} KiB/chunk, v2 {:.2} KiB/chunk",
            kib(v1),
            kib(v2)
        );
    }
}

#[cfg(test)]
mod visual_interest_memo_tests;
