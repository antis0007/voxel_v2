//! Guidebook pages authored in assets/guidebook.ron. A page unlocks when the
//! player has demonstrated its condition (event counts or earlier pages), not
//! by reading ahead. Not saved; the recipe book lists pages when the
//! `guide_tab` preference (Controls screen) or `VOXEL_GUIDE_TAB=1` is on.
#![allow(dead_code)]
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::OnceLock;

const SOURCE: &str = include_str!("../../../../assets/guidebook.ron");

#[derive(Deserialize, Clone, Debug)]
pub enum Unlock {
    /// Named demonstrated event reached at least this many times.
    Event(String, u32),
    /// All listed pages already unlocked.
    All(Vec<String>),
}

#[derive(Deserialize, Clone, Debug)]
pub struct Page {
    pub id: String,
    pub title: String,
    pub text: String,
    pub unlock: Unlock,
    /// Machine status string this page explains, if any.
    #[serde(default)]
    pub status: Option<String>,
}

/// The page table, parsed once; a malformed table yields no pages.
pub fn pages() -> &'static [Page] {
    static PAGES: OnceLock<Vec<Page>> = OnceLock::new();
    PAGES.get_or_init(|| ron::from_str(SOURCE).unwrap_or_default())
}

/// 0 unread, 1 shown, 2 hidden.
static TAB_PREF: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
const TAB_PREF_FILE: &str = "guide_tab.pref";

fn tab_pref_path() -> std::path::PathBuf {
    super::storage::save_directory().join(TAB_PREF_FILE)
}

/// Recipe-book page list switch: the `guide_tab` preference (default off) or
/// `VOXEL_GUIDE_TAB=1`; off keeps the old tabs.
pub fn tab_enabled() -> bool {
    use std::sync::atomic::Ordering;
    match TAB_PREF.load(Ordering::Relaxed) {
        0 => {
            let shown = std::env::var("VOXEL_GUIDE_TAB").as_deref() == Ok("1")
                || std::fs::read(tab_pref_path()).is_ok_and(|b| b.first() == Some(&b'1'));
            TAB_PREF.store(if shown { 1 } else { 2 }, Ordering::Relaxed);
            shown
        }
        v => v == 1,
    }
}

/// Sets and stores the `guide_tab` preference; a failed write keeps it for this session.
pub fn set_tab_enabled(shown: bool) {
    TAB_PREF.store(if shown { 1 } else { 2 }, std::sync::atomic::Ordering::Relaxed);
    if super::storage::read_only() {
        return;
    }
    let written = std::fs::create_dir_all(super::storage::save_directory())
        .and_then(|()| std::fs::write(tab_pref_path(), if shown { b"1" } else { b"0" }));
    if let Err(e) = written {
        eprintln!("[guide] Cannot write guide tab preference: {e}");
    }
}

static NOTICE_PREF: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
const NOTICE_PREF_FILE: &str = "guide_notices.pref";

/// New-page notice switch: the `guide_notices` preference (default off).
pub fn notice_enabled() -> bool {
    use std::sync::atomic::Ordering;
    match NOTICE_PREF.load(Ordering::Relaxed) {
        0 => {
            let on = std::fs::read(super::storage::save_directory().join(NOTICE_PREF_FILE))
                .is_ok_and(|b| b.first() == Some(&b'1'));
            NOTICE_PREF.store(if on { 1 } else { 2 }, Ordering::Relaxed);
            on
        }
        v => v == 1,
    }
}

/// Sets and stores the `guide_notices` preference; a failed write keeps it for this session.
pub fn set_notice_enabled(on: bool) {
    NOTICE_PREF.store(if on { 1 } else { 2 }, std::sync::atomic::Ordering::Relaxed);
    if super::storage::read_only() {
        return;
    }
    let written = std::fs::create_dir_all(super::storage::save_directory())
        .and_then(|()| std::fs::write(super::storage::save_directory().join(NOTICE_PREF_FILE), if on { b"1" } else { b"0" }));
    if let Err(e) = written {
        eprintln!("[guide] Cannot write guide notice preference: {e}");
    }
}

/// Pages unlocked now that were not in `before`.
pub fn newly_unlocked(state: &GuidebookState, before: &std::collections::BTreeSet<String>) -> Vec<&'static Page> {
    pages().iter().filter(|p| state.unlocked.contains(&p.id) && !before.contains(&p.id)).collect()
}

/// Title, body and unlocked flag per page; locked bodies are the blocked line.
pub fn page_rows(state: &GuidebookState) -> Vec<(String, String, bool)> {
    let pages = pages();
    pages.iter().map(|p| match state.open(pages, &p.id) {
        Ok(page) => (p.title.clone(), page.text.clone(), true),
        Err(line) => (p.title.clone(), line, false),
    }).collect()
}

/// Guide page id explaining a machine's operating status, from guidebook.ron.
pub fn page_for_status(pages: &[Page], status: &str) -> Option<String> {
    pages.iter().find(|p| p.status.as_deref() == Some(status)).map(|p| p.id.clone())
}

/// Index in `page_rows` of the guide page explaining `status`, if any.
pub fn status_row(_state: &GuidebookState, status: &str) -> Option<usize> {
    let pages = pages();
    let id = page_for_status(pages, status)?;
    pages.iter().position(|p| p.id == id)
}

#[derive(Clone, Default, Debug)]
pub struct GuidebookState {
    pub events: BTreeMap<String, u32>,
    pub unlocked: Vec<String>,
    /// Pages already announced this session (not saved).
    pub announced: std::collections::BTreeSet<String>,
}

impl GuidebookState {
    pub fn record(&mut self, event: &str, n: u32) {
        let c = self.events.entry(event.to_string()).or_insert(0);
        *c = c.saturating_add(n);
    }

    /// Thaumometer scan: records the scanned item once; true when it was new knowledge.
    pub fn record_scan(&mut self, item_name: &str) -> bool {
        let key = format!("scan:{item_name}");
        if self.events.contains_key(&key) { return false }
        self.record(&key, 1);
        self.record("scan", 1);
        true
    }

    /// Run on fixed ticks; returns ids newly unlocked.
    pub fn evaluate(&mut self, pages: &[Page]) -> Vec<String> {
        let mut fresh = Vec::new();
        loop {
            let mut changed = false;
            for p in pages {
                if self.unlocked.contains(&p.id) { continue }
                let ok = match &p.unlock {
                    Unlock::Event(e, n) => self.events.get(e).copied().unwrap_or(0) >= *n,
                    Unlock::All(ids) => ids.iter().all(|i| self.unlocked.contains(i)),
                };
                if ok {
                    self.unlocked.push(p.id.clone());
                    fresh.push(p.id.clone());
                    changed = true;
                }
            }
            if !changed { break }
        }
        fresh
    }

    /// Open request: page text when unlocked, else a blocked message.
    pub fn open<'a>(&self, pages: &'a [Page], id: &str) -> Result<&'a Page, String> {
        match pages.iter().find(|p| p.id == id) {
            Some(p) if self.unlocked.contains(&p.id) => Ok(p),
            Some(_) => Err("Page locked: do the task first.".to_string()),
            None => Err("No such page.".to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_row_matches_known_status() {
        let state = GuidebookState::default();
        assert!(status_row(&state, "Output blocked").is_some());
    }

    #[test]
    fn status_row_unknown_is_none() {
        let state = GuidebookState::default();
        assert_eq!(status_row(&state, "No such status"), None);
    }
}
