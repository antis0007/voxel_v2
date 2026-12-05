//! `assets/sites.ron`: large generated sites and their spawner rooms. Data only; placement is
//! dormant until a generator gate names it.
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

const SOURCE: &str = include_str!("../../../assets/sites.ron");

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SiteRoom {
    pub kind: String,
    pub mob: String,
    pub count: u32,
    pub spawner: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SiteDef {
    pub id: String,
    pub biomes: Vec<String>,
    pub gate: u32,
    pub spacing_chunks: u32,
    pub footprint: (u32, u32, u32),
    pub rooms: Vec<SiteRoom>,
    /// Per-world cap on placed sites; 0 means no cap.
    #[serde(default)]
    pub max_per_world: u32,
    /// Number of portal frame slots in the site's portal room; 0 means none.
    #[serde(default)]
    pub portal_frame_slots: u32,
    /// Stacked levels; 0 or 1 means a single level.
    #[serde(default)]
    pub levels: u32,
    /// Total room budget across all levels; 0 means rooms.len() per level, uncapped.
    #[serde(default)]
    pub room_budget: u32,
    /// Minimum depth below the surface in metres; 0 means no limit.
    #[serde(default)]
    pub min_depth_m: u32,
    /// Percent chance each portal frame starts filled; 0 means all empty.
    #[serde(default)]
    pub portal_frame_filled_pct: u32,
}

/// Seeded initial state of each portal frame slot of the site in cell (cx, cz); true = filled.
pub fn portal_frames(site: &SiteDef, seed: u64, cx: i32, cz: i32) -> Vec<bool> {
    (0..site.portal_frame_slots).map(|i| {
        let mut h = seed ^ 0xC2B2_AE3D_27D4_EB4F;
        for v in [cx as i64 as u64, cz as i64 as u64, site.gate as u64, i as u64] {
            h = (h ^ v).wrapping_mul(0xFF51_AFD7_ED55_8CCD);
            h ^= h >> 32;
        }
        h % 100 < site.portal_frame_filled_pct as u64
    }).collect()
}

/// Rooms per level under the budget. Every level keeps at least one room (the stair/shaft
/// connector) so levels stay traversable; placement stops when the budget is spent.
pub fn level_plan(site: &SiteDef, seed: u64) -> Vec<u32> {
    let levels = site.levels.max(1);
    let mut left = if site.room_budget == 0 { u32::MAX } else { site.room_budget };
    let mut out = Vec::new();
    for l in 0..levels {
        if left == 0 { break; }
        let h = (seed ^ (l as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15)).wrapping_mul(0xFF51_AFD7_ED55_8CCD);
        let want = 1 + (site.rooms.len() as u32 + (h >> 40) as u32 % 3).saturating_sub(1);
        let n = want.min(left).max(1);
        left -= n.min(left);
        out.push(n);
    }
    out
}

/// Seeded placement roll for one spacing cell: true when `site` is placed in cell (cx, cz).
/// Pure hash of seed and cell, no clock. The caller enforces `max_per_world` by counting
/// accepted cells in a stable order.
pub fn site_in_cell(site: &SiteDef, seed: u64, cx: i32, cz: i32) -> bool {
    if site.gate == 0 { return false; }
    let mut h = seed ^ 0x9E37_79B9_7F4A_7C15;
    for v in [cx as i64 as u64, cz as i64 as u64, site.gate as u64] {
        h = (h ^ v).wrapping_mul(0xFF51_AFD7_ED55_8CCD);
        h ^= h >> 32;
    }
    h % 3 == 0
}

/// Accepted cells of `site` in the square of cells [-radius, radius], scanned in a stable
/// row-major order and truncated to `max_per_world` (0 = uncapped).
pub fn capped_cells(site: &SiteDef, seed: u64, radius: i32) -> Vec<(i32, i32)> {
    let cap = if site.max_per_world == 0 { usize::MAX } else { site.max_per_world as usize };
    let mut out = Vec::new();
    for cz in -radius..=radius {
        for cx in -radius..=radius {
            if out.len() >= cap { return out; }
            if site_in_cell(site, seed, cx, cz) { out.push((cx, cz)); }
        }
    }
    out
}

/// The parsed `assets/sites.ron`, loaded once. A bad file yields no sites.
pub fn sites() -> &'static [SiteDef] {
    static TABLE: OnceLock<Vec<SiteDef>> = OnceLock::new();
    TABLE.get_or_init(|| ron::from_str(SOURCE).unwrap_or_default())
}
