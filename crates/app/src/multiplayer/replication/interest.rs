//! Sender-side interest filter for terrain cells (ENG-META-12 first slice).
//! Off by default (`assets/multiplayer_interest.ron`); when off every cell passes.
use glam::{IVec3, Vec3};
use std::collections::BTreeMap;

#[derive(serde::Deserialize, Clone, Copy)]
struct Row {
    enabled: bool,
    radius_chunks: i32,
    hysteresis: i32,
}

fn row() -> Row {
    ron::from_str(include_str!("../../../../../assets/multiplayer_interest.ron"))
        .unwrap_or(Row { enabled: false, radius_chunks: 12, hysteresis: 2 })
}

/// Most out-of-range cells held per peer before they are sent regardless.
const MAX_DEFERRED: usize = 65_536;

pub struct Interest {
    enabled: bool,
    radius: i32,
    hysteresis: i32,
    center: Option<IVec3>,
    /// Held-back cells keyed by position, latest value wins.
    deferred: BTreeMap<[i32; 3], u32>,
}

impl Default for Interest {
    fn default() -> Self {
        let r = row();
        Self { enabled: r.enabled, radius: r.radius_chunks.max(1), hysteresis: r.hysteresis.max(0), center: None, deferred: BTreeMap::new() }
    }
}

impl Interest {
    fn with(radius: i32, hysteresis: i32) -> Self {
        Self { enabled: true, radius, hysteresis, center: None, deferred: BTreeMap::new() }
    }

    fn chunk(p: [i32; 3]) -> IVec3 { crate::world::chunk_coord_from_world_block(IVec3::from_array(p)) }

    fn near(&self, c: IVec3, limit: i32) -> bool {
        self.center.is_none_or(|m| (c - m).abs().max_element() <= limit)
    }

    /// Release held cells now in range into `cells`, then hold back cells out of range.
    pub fn filter(&mut self, cells: &mut std::collections::HashMap<[i32; 3], u32>, body: Vec3) {
        if !self.enabled { return; }
        self.center = Some(crate::world::chunk_coord_from_world_block(body.floor().as_ivec3()));
        let radius = self.radius;
        let released: Vec<[i32; 3]> = self.deferred.keys().copied().filter(|&p| self.near(Self::chunk(p), radius)).collect();
        for p in released {
            if let Some(b) = self.deferred.remove(&p) { cells.entry(p).or_insert(b); }
        }
        let limit = radius + self.hysteresis;
        let held: Vec<[i32; 3]> = cells.keys().copied().filter(|&p| !self.near(Self::chunk(p), limit)).collect();
        for p in held {
            if let Some(b) = cells.remove(&p) { self.deferred.insert(p, b); }
        }
        // Bound held memory: past the cap, send the excess anyway (lossless).
        while self.deferred.len() > MAX_DEFERRED {
            let Some((p, b)) = self.deferred.pop_first() else { break };
            cells.entry(p).or_insert(b);
        }
    }
}

/// Read-only probe: configured state plus a synthetic far-cell filter pass on a fresh filter.
pub fn probe() -> serde_json::Value {
    let mut i = Interest::default();
    let mut cells = std::collections::HashMap::new();
    cells.insert([32 * 1000, 0, 0], 1u32);
    i.filter(&mut cells, Vec3::ZERO);
    // Forced-on synthetic run: far cell held, near cell passed, far cell released on approach.
    let mut f = Interest::with(2, 1);
    let mut c = std::collections::HashMap::new();
    c.insert([32 * 40, 0, 0], 7u32);
    c.insert([0, 0, 0], 1u32);
    f.filter(&mut c, Vec3::ZERO);
    let (held, near_passed) = (f.deferred.len(), c.len());
    f.filter(&mut c, Vec3::new(32.0 * 39.0, 0.0, 0.0));
    let released = c.contains_key(&[32 * 40, 0, 0]);
    // Hysteresis band: radius 2 + 1, so chunk 3 passes and chunk 4 is held.
    let mut b = Interest::with(2, 1);
    let mut bc = std::collections::HashMap::new();
    bc.insert([32 * 3, 0, 0], 1u32);
    bc.insert([32 * 4, 0, 0], 2u32);
    b.filter(&mut bc, Vec3::ZERO);
    let (band_passed, band_held) = (bc.contains_key(&[32 * 3, 0, 0]), b.deferred.len());
    // Cap: far cells beyond MAX_DEFERRED are sent anyway, so none are lost.
    let mut o = Interest::with(2, 1);
    let mut oc = std::collections::HashMap::new();
    let total = MAX_DEFERRED + 10;
    for k in 0..total as i32 { oc.insert([32 * 40 + k, 0, 0], 1u32); }
    o.filter(&mut oc, Vec3::ZERO);
    let (cap_held, cap_sent) = (o.deferred.len(), oc.len());
    serde_json::json!({
        "forced_cap_held": cap_held, "forced_cap_sent": cap_sent, "forced_cap_total": total,
        "forced_band_passed": band_passed, "forced_band_held": band_held,
        "forced_far_held": held, "forced_near_passed": near_passed, "forced_far_released": released,
        "enabled": i.enabled, "radius_chunks": i.radius, "hysteresis": i.hysteresis,
        "max_deferred": MAX_DEFERRED, "far_cell_deferred": i.deferred.len(),
        "far_cell_passed": cells.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn far_cell_is_held_then_released() {
        let mut i = Interest::with(2, 1);
        let mut cells = std::collections::HashMap::new();
        cells.insert([32 * 40, 0, 0], 7u32);
        i.filter(&mut cells, Vec3::ZERO);
        assert!(cells.is_empty());
        i.filter(&mut cells, Vec3::new(32.0 * 39.0, 0.0, 0.0));
        assert_eq!(cells.get(&[32 * 40, 0, 0]), Some(&7));
    }
}
