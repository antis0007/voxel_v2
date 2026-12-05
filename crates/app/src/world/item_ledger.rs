//! Append-only hash-chained item ledger (ENG-META-17 first slice).
//! Not yet attached to `World`, `Command::Give` or the save sidecar.
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    CreativeGrant,
    Drop,
    Pickup,
    Craft,
    Machine,
    Trade,
    Loss,
    Migrate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub seq: u64,
    pub step: u64,
    pub actor: u32,
    pub item: u64,
    pub delta: i32,
    pub reason: Reason,
    pub prev: u64,
    pub hash: u64,
}

fn mix(mut h: u64, v: u64) -> u64 {
    for b in v.to_le_bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Stable key for an item from its debug form (FNV-1a).
pub fn item_key(item: &impl std::fmt::Debug) -> u64 {
    format!("{item:?}").bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| mix(h, u64::from(b)))
}

fn entry_hash(e: &Entry) -> u64 {
    [e.seq, e.step, u64::from(e.actor), e.item, e.delta as i64 as u64, e.reason as u64, e.prev]
        .into_iter()
        .fold(0xcbf2_9ce4_8422_2325, mix)
}

/// Per-item totals keyed by item name.
pub fn totals<'a>(stacks: impl Iterator<Item = (String, u32)>) -> BTreeMap<String, i64> {
    let mut map = BTreeMap::new();
    for (name, count) in stacks {
        *map.entry(name).or_insert(0) += i64::from(count);
    }
    map
}

/// One `ledger: <id> before=<n> after=<m>` line per changed id not in `allowed`.
pub fn diff_lines(before: &BTreeMap<String, i64>, after: &BTreeMap<String, i64>, allowed: &[String]) -> Vec<String> {
    let mut ids: Vec<&String> = before.keys().chain(after.keys()).collect();
    ids.sort();
    ids.dedup();
    ids.into_iter()
        .filter(|id| !allowed.contains(id))
        .filter_map(|id| {
            let (b, a) = (before.get(id).copied().unwrap_or(0), after.get(id).copied().unwrap_or(0));
            (a != b).then(|| format!("ledger: {id} before={b} after={a}"))
        })
        .collect()
}

#[derive(Clone, Debug, Default)]
pub struct Ledger {
    pub enabled: bool,
    pub head: u64,
    pub seq: u64,
    pub balance: BTreeMap<u64, i64>,
    pub tail: Vec<Entry>,
}

impl Ledger {
    pub fn record(&mut self, step: u64, actor: u32, item: u64, delta: i32, reason: Reason) {
        if !self.enabled {
            return;
        }
        let mut e = Entry { seq: self.seq, step, actor, item, delta, reason, prev: self.head, hash: 0 };
        e.hash = entry_hash(&e);
        self.head = e.hash;
        self.seq += 1;
        *self.balance.entry(item).or_insert(0) += i64::from(delta);
        if self.tail.len() >= 256 {
            self.tail.remove(0);
        }
        self.tail.push(e);
    }

    /// Switches recording on when env `AXIOM_ITEM_LEDGER=1`; otherwise leaves it as is.
    pub fn enable_from_env(&mut self) {
        if !self.enabled && std::env::var("AXIOM_ITEM_LEDGER").is_ok_and(|v| v == "1") {
            self.enabled = true;
        }
    }

    /// Entry count and chain check, or None while recording is off.
    pub fn summary(&self) -> Option<(u64, bool)> {
        self.enabled.then(|| (self.seq, self.verify()))
    }

    /// Read-only JSON view: state, chain check, codec round trip and last `limit` entries.
    pub fn observe(&self, limit: usize) -> serde_json::Value {
        let skip = self.tail.len().saturating_sub(limit);
        let tail: Vec<_> = self.tail[skip..]
            .iter()
            .map(|e| serde_json::json!({"seq": e.seq, "step": e.step, "item": e.item, "delta": e.delta, "reason": format!("{:?}", e.reason)}))
            .collect();
        let text = self.to_text();
        let round_trip = Self::from_text(&text, self.enabled)
            .is_some_and(|l| l.head == self.head && l.seq == self.seq && l.balance == self.balance);
        serde_json::json!({"enabled": self.enabled, "seq": self.seq, "head": self.head.to_string(),
            "chain_ok": self.verify(), "tail_len": self.tail.len(), "balance_keys": self.balance.len(),
            "codec_round_trip": round_trip, "tail": tail})
    }

    /// Text sidecar: `head seq` then one `item balance` line per key.
    pub fn to_text(&self) -> String {
        let mut s = format!("{} {}\n", self.head, self.seq);
        for (k, v) in &self.balance {
            s.push_str(&format!("{k} {v}\n"));
        }
        s
    }

    /// Bounded decode; bad lines are skipped, a bad header yields None.
    pub fn from_text(text: &str, enabled: bool) -> Option<Self> {
        let mut lines = text.lines();
        let mut h = lines.next()?.split_whitespace();
        let (head, seq) = (h.next()?.parse().ok()?, h.next()?.parse().ok()?);
        let mut ledger = Self { enabled, head, seq, ..Self::default() };
        for line in lines.take(100_000) {
            let mut p = line.split_whitespace();
            if let (Some(Ok(k)), Some(Ok(v))) = (p.next().map(str::parse::<u64>), p.next().map(str::parse::<i64>)) {
                ledger.balance.insert(k, v);
            }
        }
        Some(ledger)
    }

    /// Checks the retained tail links and ends at `head`.
    pub fn verify(&self) -> bool {
        let mut prev = self.tail.first().map(|e| e.prev);
        for e in &self.tail {
            if Some(e.prev) != prev || e.hash != entry_hash(e) {
                return false;
            }
            prev = Some(e.hash);
        }
        self.tail.is_empty() || prev == Some(self.head)
    }

    /// True when ledger balance equals the live inventory count.
    pub fn balanced(&self, live: &BTreeMap<u64, i64>) -> bool {
        self.balance.iter().all(|(k, v)| live.get(k).copied().unwrap_or(0) == *v)
            && live.iter().all(|(k, v)| *v == 0 || self.balance.contains_key(k))
    }
}
