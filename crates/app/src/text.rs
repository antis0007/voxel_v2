//! String keys with per-locale RON tables. Lookup: active locale, then en, then the fallback literal.
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::LazyLock;

#[derive(serde::Deserialize)]
struct Row {
    key: String,
    text: String,
}

type Table = Vec<(&'static str, &'static str)>;

fn load(src: &str) -> Table {
    let rows: Vec<Row> = ron::from_str(src).unwrap_or_default();
    rows.into_iter()
        .map(|r| (&*Box::leak(r.key.into_boxed_str()), &*Box::leak(r.text.into_boxed_str())))
        .collect()
}

static LOCALES: LazyLock<Vec<(&'static str, Table)>> =
    LazyLock::new(|| {
        let en = load(include_str!("../../../assets/text/en.ron"));
        // Pseudo-locale for layout checks: every string wrapped in brackets and padded ~30%.
        let qps: Table = en
            .iter()
            .map(|(k, t)| {
                let pad = "~".repeat(t.chars().count() * 3 / 10);
                (*k, &*Box::leak(format!("[{t}{pad}]").into_boxed_str()))
            })
            .collect();
        vec![("en", en), ("qps", qps)]
    });
static ACTIVE: AtomicU8 = AtomicU8::new(0);

fn find(table: &Table, key: &str) -> Option<&'static str> {
    table.iter().find(|(k, _)| *k == key).map(|(_, t)| *t).filter(|t| !t.is_empty())
}

/// Translate `key`; never panics and never returns an empty string for a non-empty fallback.
pub fn tr(key: &str, fallback: &'static str) -> &'static str {
    let locales = &*LOCALES;
    let active = usize::from(ACTIVE.load(Ordering::Relaxed));
    locales
        .get(active)
        .and_then(|l| find(&l.1, key))
        .or_else(|| locales.first().and_then(|l| find(&l.1, key)))
        .unwrap_or(fallback)
}

/// Read-only table lookup (no fallback, no global locale change); `None` when the key is absent.
pub fn lookup(key: &str, locale: Option<&str>) -> Option<&'static str> {
    let locales = &*LOCALES;
    let l = match locale {
        Some(code) => locales.iter().find(|(c, _)| *c == code)?,
        None => locales.get(usize::from(ACTIVE.load(Ordering::Relaxed)))?,
    };
    find(&l.1, key)
}

/// Translate a template and substitute `{0}`, `{1}`... with `args`; unknown placeholders stay as written.
pub fn tr_fmt(key: &str, fallback: &'static str, args: &[&str]) -> String {
    let mut out = tr(key, fallback).to_string();
    for (i, a) in args.iter().enumerate() {
        out = out.replace(&format!("{{{i}}}"), a);
    }
    out
}

/// Select a locale by code; false when unknown (active locale unchanged).
pub fn set_locale(code: &str) -> bool {
    match LOCALES.iter().position(|(c, _)| *c == code) {
        Some(i) => {
            ACTIVE.store(i as u8, Ordering::Relaxed);
            true
        }
        None => false,
    }
}
