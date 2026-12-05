//! Room purpose (gate 696): each room kind gets one key shape beside a clear
//! sight strip along the room's long axis. Rows come from
//! `assets/dungeon_purposes.ron`, one per line. Dormant below `VERSION`.
use super::{Complex, Kind, Room};
use crate::BlockId as B;
use std::sync::OnceLock;

pub const VERSION: u32 = 696;

pub fn active(v: u32) -> bool {
    v >= VERSION
}

/// Number of valid rows parsed from the purpose table (read-only probe).
pub fn row_count() -> usize {
    parse(TABLE).len()
}

/// Room kind names in the purpose table (read-only probe, <=16).
pub fn row_kinds() -> Vec<String> {
    parse(TABLE).into_iter().take(16).map(|r| r.kind).collect()
}

/// Key shape names per table row, same order as `row_kinds` (read-only probe, <=16).
pub fn row_shapes() -> Vec<String> {
    parse(TABLE).into_iter().take(16).map(|r| format!("{:?}", r.shape)).collect()
}

/// Purpose text per table row, same order as `row_kinds` (read-only probe, <=16).
pub fn row_purposes() -> Vec<String> {
    parse(TABLE).into_iter().take(16).map(|r| r.purpose).collect()
}

/// Sight strip width in metres per table row, same order as `row_kinds` (read-only probe, <=16).
pub fn row_strip_widths() -> Vec<f32> {
    parse(TABLE).into_iter().take(16).map(|r| r.strip_w_m).collect()
}

pub fn row_strip_heights() -> Vec<f32> {
    parse(TABLE).into_iter().take(16).map(|r| r.strip_h_m).collect()
}

/// Whether each row clears clutter from its sight strip (read-only probe, <=16).
pub fn row_clear_clutter() -> Vec<bool> {
    parse(TABLE).into_iter().take(16).map(|r| r.clear_clutter).collect()
}

/// Key shape size in metres per table row, same order as `row_kinds` (read-only probe, <=16).
pub fn row_sizes() -> Vec<f32> {
    parse(TABLE).into_iter().take(16).map(|r| r.size_m).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    Dais,
    Pillar,
    Ring,
    Pair,
}

struct Row {
    kind: String,
    purpose: String,
    shape: Shape,
    size_m: f32,
    strip_w_m: f32,
    strip_h_m: f32,
    clear_clutter: bool,
}

const TABLE: &str = include_str!("../../../../../assets/dungeon_purposes.ron");

fn field<'a>(row: &'a str, key: &str) -> Option<&'a str> {
    let tag = format!("{key}:");
    let start = row.find(&tag)? + tag.len();
    let rest = &row[start..];
    let end = match (rest.find(','), rest.find(')')) {
        (Some(a), Some(b)) => a.min(b),
        (a, b) => a.or(b)?,
    };
    Some(rest[..end].trim().trim_matches('"'))
}

fn parse(text: &str) -> Vec<Row> {
    text.lines()
        .filter(|l| l.contains("kind:") && !l.trim_start().starts_with("//"))
        .filter_map(|l| {
            let shape = match field(l, "shape")? {
                "Dais" => Shape::Dais,
                "Pillar" => Shape::Pillar,
                "Ring" => Shape::Ring,
                "Pair" => Shape::Pair,
                _ => return None,
            };
            Some(Row {
                kind: field(l, "kind")?.to_string(),
                purpose: field(l, "purpose").unwrap_or("").to_string(),
                shape,
                size_m: field(l, "size_m")?.parse().ok()?,
                strip_w_m: field(l, "strip_w_m")?.parse().ok()?,
                strip_h_m: field(l, "strip_h_m")?.parse().ok()?,
                clear_clutter: field(l, "clear_clutter")?.parse().ok()?,
            })
        })
        .collect()
}

fn row(r: &Room) -> Option<&'static Row> {
    static ROWS: OnceLock<Vec<Row>> = OnceLock::new();
    if matches!(r.kind, Kind::Reveal | Kind::Core | Kind::Labyrinth | Kind::Orrery) || r.cache {
        return None;
    }
    let name = format!("{:?}", r.kind);
    ROWS.get_or_init(|| parse(TABLE)).iter().find(|p| p.kind == name)
}

/// Distance from the strip axis (room-local) and the perpendicular centre.
fn local(r: &Room, rx: f32, rz: f32) -> (f32, f32, bool) {
    let (w, d) = (r.w(), r.d());
    if w >= d { (rx, rz - d * 0.5, true) } else { (rz, rx - w * 0.5, false) }
}

/// True where props and damage must leave the sight strip empty.
pub fn clear(r: &Room, rx: f32, rz: f32, fy: f32) -> bool {
    let Some(p) = row(r) else { return false };
    let (_, across, _) = local(r, rx, rz);
    p.clear_clutter && across.abs() < p.strip_w_m * 0.5 && fy < p.strip_h_m
}

/// The room's one key shape, beside the strip.
pub fn key(c: &Complex, r: &Room, rx: f32, rz: f32, fy: f32) -> Option<B> {
    let p = row(r)?;
    let (w, d) = (r.w(), r.d());
    let (along, across, _) = local(r, rx, rz);
    let half_short = w.min(d) * 0.5;
    let off = p.strip_w_m * 0.5 + p.size_m * 0.5 + 0.3;
    if off + p.size_m * 0.5 > half_short - super::WALL {
        return None;
    }
    let side = if r.salt & 1 == 0 { 1.0 } else { -1.0 };
    let along_c = w.max(d) * 0.5;
    let (da, dc) = (along - along_c, across - side * off);
    let half = p.size_m * 0.5;
    let top = r.h.min(p.strip_h_m + 1.0);
    let hit = match p.shape {
        Shape::Dais => da.abs() < half && dc.abs() < half && fy < 0.6,
        Shape::Pillar => da.hypot(dc) < half * 0.5 && fy < top,
        Shape::Ring => {
            let q = da.hypot(dc);
            q < half && q > half - 0.6 && fy < 1.0
        }
        Shape::Pair => {
            let q = (da.abs() - half * 0.5).hypot(dc);
            q < half * 0.3 && fy < top
        }
    };
    hit.then_some(c.pal.trim)
}
