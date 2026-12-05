//! Tick-stamped log of inbound host packets, off by default (assets/session_record.ron).
use engine_net::protocol::PlayerId;
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::{Mutex, OnceLock}};

const LOG_VERSION: u32 = 1;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordRules {
    pub enabled: bool,
    pub max_entries: usize,
    pub checkpoint_every_ticks: u64,
    pub dir: String,
    /// Path of a verified session log to feed the host instead of live packets; empty = off.
    #[serde(default)]
    pub replay: String,
}

impl RecordRules {
    pub fn load() -> Self {
        ron::from_str(include_str!("../../../../assets/session_record.ron")).unwrap_or(Self {
            enabled: false, max_entries: 200_000, checkpoint_every_ticks: 100, dir: "logs/sessions".into(),
            replay: String::new(),
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LogEntry { pub tick: u64, pub player: u32, pub bytes: Vec<u8> }

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionLog {
    pub version: u32,
    pub world_seed: u64,
    pub build: String,
    pub rules_hash: u64,
    pub entries: Vec<LogEntry>,
    pub checkpoints: Vec<(u64, u64)>,
    pub truncated: bool,
}

pub struct Recorder { pub log: SessionLog, path: PathBuf, tick: u64, rules: RecordRules }

fn fnv(mut h: u64, bytes: &[u8]) -> u64 {
    for b in bytes { h = (h ^ *b as u64).wrapping_mul(0x100_0000_01b3); }
    h
}

impl Recorder {
    pub fn new(rules: RecordRules, path: PathBuf) -> Self {
        let log = SessionLog {
            version: LOG_VERSION, build: env!("CARGO_PKG_VERSION").into(),
            rules_hash: fnv(0xcbf2_9ce4_8422_2325, format!("{rules:?}").as_bytes()),
            ..Default::default()
        };
        Self { log, path, tick: 0, rules }
    }

    /// Appends one host poll's packets in arrival order, then advances the tick.
    pub fn on_poll(&mut self, packets: &[(PlayerId, Vec<u8>)]) {
        for (player, bytes) in packets {
            if self.log.entries.len() >= self.rules.max_entries { self.log.truncated = true; break; }
            self.log.entries.push(LogEntry { tick: self.tick, player: *player, bytes: bytes.clone() });
        }
        self.tick += 1;
        let every = self.rules.checkpoint_every_ticks.max(1);
        if self.tick % every == 0 { self.checkpoint(); self.finish(); }
    }

    /// Hash of every entry so far, keyed by tick.
    pub fn checkpoint(&mut self) {
        let h = self.log.entries.iter().fold(self.log.world_seed ^ 0xcbf2_9ce4_8422_2325, |h, e| {
            fnv(fnv(h, &e.tick.to_le_bytes()), &e.bytes)
        });
        self.log.checkpoints.push((self.tick, h));
    }

    /// Writes a temp file and renames it over the log.
    pub fn finish(&self) {
        let Ok(text) = ron::to_string(&self.log) else { return };
        if let Some(dir) = self.path.parent() { let _ = std::fs::create_dir_all(dir); }
        let tmp = self.path.with_extension("tmp");
        if std::fs::write(&tmp, text).is_ok() { let _ = std::fs::rename(&tmp, &self.path); }
    }
}

impl SessionLog {
    pub fn load(path: &std::path::Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        ron::from_str(&text).map_err(|e| e.to_string())
    }

    /// Packets of one tick in recorded order, for a headless replayer to feed the host.
    pub fn tick_packets(&self, tick: u64) -> impl Iterator<Item = &LogEntry> {
        // Entries are appended in tick order, so binary search keeps replay linear overall.
        let sorted = self.entries.windows(2).all(|w| w[0].tick <= w[1].tick);
        let (lo, hi) = if sorted {
            (self.entries.partition_point(|e| e.tick < tick), self.entries.partition_point(|e| e.tick <= tick))
        } else { (0, self.entries.len()) };
        self.entries[lo..hi].iter().filter(move |e| e.tick == tick)
    }

    /// Recomputes every checkpoint hash from the entries; Err names the first mismatch.
    pub fn verify(&self) -> Result<usize, String> {
        if self.version != LOG_VERSION { return Err(format!("log version {}", self.version)); }
        for (tick, want) in &self.checkpoints {
            let got = self.entries.iter().filter(|e| e.tick < *tick)
                .fold(self.world_seed ^ 0xcbf2_9ce4_8422_2325, |h, e| fnv(fnv(h, &e.tick.to_le_bytes()), &e.bytes));
            if got != *want { return Err(format!("checkpoint at tick {tick} differs")); }
        }
        Ok(self.checkpoints.len())
    }
}

/// Read-only probe: builds a fixed in-memory log, checks verify and tick_packets (sorted and unsorted).
pub fn probe(tick: u64) -> serde_json::Value {
    let mk = |t: u64, p: u32| LogEntry { tick: t, player: p, bytes: vec![t as u8, p as u8] };
    let mut log = SessionLog { version: LOG_VERSION, world_seed: 7, ..Default::default() };
    log.entries = vec![mk(0, 1), mk(0, 2), mk(1, 1), mk(3, 1), mk(3, 2), mk(3, 3), mk(5, 1)];
    let h = log.entries.iter().filter(|e| e.tick < 4)
        .fold(log.world_seed ^ 0xcbf2_9ce4_8422_2325, |h, e| fnv(fnv(h, &e.tick.to_le_bytes()), &e.bytes));
    log.checkpoints.push((4, h));
    let verified = log.verify();
    let sorted: Vec<u32> = log.tick_packets(tick).map(|e| e.player).collect();
    let mut shuffled = log.clone();
    shuffled.entries.swap(0, 6);
    let mut unsorted: Vec<u32> = shuffled.tick_packets(tick).map(|e| e.player).collect();
    let mut s2 = sorted.clone();
    s2.sort_unstable();
    unsorted.sort_unstable();
    let bad = { let mut b = log.clone(); b.checkpoints[0].1 ^= 1; b.verify().is_err() };
    serde_json::json!({
        "entries": log.entries.len(), "tick": tick, "packets": sorted, "packet_count": sorted.len(),
        "verify_ok": verified.is_ok(), "verified_checkpoints": verified.unwrap_or(0),
        "unsorted_matches": s2 == unsorted, "tamper_detected": bad,
    })
}

static REPLAYER:OnceLock<Mutex<Option<(SessionLog, u64)>>> = OnceLock::new();

/// Replay feed: when rules name a log that verifies, returns that tick's recorded
/// packets in order (None = replay off, use live packets). Past the log end yields empty.
pub fn replay_poll() -> Option<Vec<(PlayerId, Vec<u8>)>> {
    let cell = REPLAYER.get_or_init(|| {
        let rules = RecordRules::load();
        if rules.replay.is_empty() { return Mutex::new(None); }
        let log = SessionLog::load(std::path::Path::new(&rules.replay)).and_then(|l| l.verify().map(|_| l));
        match log {
            Ok(l) => Mutex::new(Some((l, 0))),
            Err(e) => { eprintln!("replay log rejected: {e}"); Mutex::new(None) }
        }
    });
    let mut guard = cell.lock().ok()?;
    let (log, tick) = guard.as_mut()?;
    let out = log.tick_packets(*tick).map(|e| (e.player, e.bytes.clone())).collect();
    let last = log.entries.iter().map(|e| e.tick).max().unwrap_or(0);
    if *tick == last + 1 {
        eprintln!("replay finished: {} packets over {} ticks, checkpoints verified", log.entries.len(), last + 1);
    }
    *tick += 1;
    Some(out)
}

static RECORDER:OnceLock<Mutex<Option<Recorder>>> = OnceLock::new();

/// Host poll hook; a no-op unless the rules file enables recording.
pub fn record_poll(packets: &[(PlayerId, Vec<u8>)]) {
    let cell = RECORDER.get_or_init(|| {
        let rules = RecordRules::load();
        Mutex::new(rules.enabled.then(|| {
            let path = PathBuf::from(&rules.dir).join("host.session.ron");
            if let Ok(prev) = SessionLog::load(&path) {
                match prev.verify() {
                    Ok(n) => eprintln!("previous session log: {n} checkpoints verified"),
                    Err(e) => eprintln!("previous session log invalid: {e}"),
                }
            }
            Recorder::new(rules, path)
        }))
    });
    if let Ok(mut guard) = cell.lock() && let Some(rec) = guard.as_mut() { rec.on_poll(packets); }
}
