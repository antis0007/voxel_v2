//! Land claims and an edit journal. With no rules the table admits every edit.
use glam::IVec3;

/// Upper bound on journalled edits kept in memory.
pub const MAX_JOURNAL: usize = 1 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaimRule { pub owner: String, pub min: IVec3, pub max: IVec3, pub members: Vec<String> }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalEntry { pub step: u64, pub key: String, pub cell: IVec3, pub old: u16, pub new: u16 }

#[derive(Clone, Debug, Default)]
pub struct Claims {
    /// Kept sorted by `min`.
    pub rules: Vec<ClaimRule>,
    pub journal: Vec<JournalEntry>,
    /// Name of the player whose request is being applied; `None` is the host/simulation.
    pub actor: Option<String>,
}

impl Claims {
    pub fn add(&mut self, rule: ClaimRule) {
        self.rules.push(rule);
        self.rules.sort_by_key(|r| (r.min.x, r.min.y, r.min.z));
    }
    /// True when no rule covers `p`, or the actor owns / is a member of the covering rule.
    pub fn allows(&self, p: IVec3) -> bool {
        let Some(actor) = self.actor.as_deref() else { return true };
        self.rules.iter().filter(|r| p.cmpge(r.min).all() && p.cmple(r.max).all())
            .all(|r| r.owner == actor || r.members.iter().any(|m| m == actor))
    }
    pub fn record(&mut self, step: u64, cell: IVec3, old: u16, new: u16) {
        if let Some(key) = self.actor.clone() {
            if self.journal.len() >= MAX_JOURNAL {
                // Drop the oldest quarter so memory stays bounded.
                self.journal.drain(..MAX_JOURNAL / 4);
            }
            self.journal.push(JournalEntry { step, key, cell, old, new });
        }
    }
    /// One line per rule: `owner|minx,miny,minz|maxx,maxy,maxz|member,member`. Journal is not saved.
    pub fn rules_to_text(&self) -> String {
        self.rules.iter().map(|r| format!("{}|{},{},{}|{},{},{}|{}\n", r.owner,
            r.min.x, r.min.y, r.min.z, r.max.x, r.max.y, r.max.z, r.members.join(","))).collect()
    }
    /// Inverse of `rules_to_text`; malformed lines are skipped and the count is bounded.
    pub fn rules_from_text(&mut self, text: &str) {
        fn v(s: &str) -> Option<IVec3> {
            let mut it = s.split(',').map(|n| n.trim().parse::<i32>());
            let (x, y, z) = (it.next()?.ok()?, it.next()?.ok()?, it.next()?.ok()?);
            it.next().is_none().then_some(IVec3::new(x, y, z))
        }
        for line in text.lines().take(4096) {
            let mut f = line.split('|');
            let (Some(o), Some(a), Some(b), Some(m)) = (f.next(), f.next(), f.next(), f.next()) else { continue };
            let (Some(a), Some(b)) = (v(a), v(b)) else { continue };
            let members = m.split(',').filter(|s| !s.is_empty()).map(str::to_string).collect();
            self.add(ClaimRule { owner: o.to_string(), min: a.min(b), max: a.max(b), members });
        }
    }
    /// Removes and returns the entries by `key` with `step >= since`, newest first,
    /// so the caller can write each `old` value back.
    pub fn rollback(&mut self, key: &str, since: u64) -> Vec<JournalEntry> {
        // Single pass: avoids O(n^2) Vec::remove on a journal of up to 1M entries.
        let (mut out, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.journal)
            .into_iter().partition(|e| e.key == key && e.step >= since);
        self.journal = keep;
        out.reverse();
        out
    }
}
