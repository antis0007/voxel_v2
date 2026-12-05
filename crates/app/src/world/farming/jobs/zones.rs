//! Painted stockpile zones. An empty layer leaves the single marked chest in charge.
use super::{World, known};
use glam::IVec3;
use serde::{Deserialize, Serialize};

pub(super) const MAX_ZONES: usize = 8;
pub(super) const MAX_SIZE: [i32; 3] = [16, 8, 16];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Zone {
    pub id: u16,
    pub min: [i32; 3],
    pub max: [i32; 3],
    #[serde(default)]
    pub priority: u8,
    /// Item debug-name prefixes this zone accepts; empty accepts everything.
    #[serde(default)]
    pub filter: Vec<String>,
}

impl Zone {
    fn accepts(&self, item: Option<&str>) -> bool {
        self.filter.is_empty() || item.is_none_or(|i| self.filter.iter().any(|f| i.starts_with(f.as_str())))
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct ZoneLayer {
    pub zones: Vec<Zone>,
    pub next_id: u16,
}

impl super::State {
    /// Read-only: (stockpile chest, zones as (id, min, max, priority, filter)).
    #[allow(clippy::type_complexity)]
    pub(crate) fn zone_report(&self) -> (Option<[i32; 3]>, Vec<(u16, [i32; 3], [i32; 3], u8, Vec<String>)>) {
        let z = self.zones.zones.iter().map(|z| (z.id, z.min, z.max, z.priority, z.filter.clone())).collect();
        (self.stockpile, z)
    }
}

impl ZoneLayer {
    pub fn is_empty(&self) -> bool { self.zones.is_empty() }

    /// Paint a box between two corners; the status string names a blocked paint.
    pub fn paint(&mut self, a: IVec3, b: IVec3) -> Result<u16, &'static str> {
        if self.zones.len() >= MAX_ZONES { return Err("Zone limit reached"); }
        let (lo, hi) = (a.min(b), a.max(b));
        let d = hi - lo + IVec3::ONE;
        if d.x > MAX_SIZE[0] || d.y > MAX_SIZE[1] || d.z > MAX_SIZE[2] { return Err("Zone too large"); }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let filter = default_filters().get(self.zones.len()).cloned().unwrap_or_default();
        self.zones.push(Zone { id, min: lo.to_array(), max: hi.to_array(), priority: self.zones.len() as u8, filter });
        Ok(id)
    }

    /// Remove the zone containing `p`; true when one was removed.
    pub fn erase(&mut self, p: IVec3) -> bool {
        let before = self.zones.len();
        self.zones.retain(|z| !contains(z, p));
        self.zones.len() != before
    }

    /// First chest inside a zone: priority descending, zone id, then (y, z, x).
    pub fn pick_chest(&self, world: &World, item: Option<&str>) -> Option<IVec3> {
        let mut order: Vec<&Zone> = self.zones.iter().filter(|z| z.accepts(item)).collect();
        order.sort_by_key(|z| (std::cmp::Reverse(z.priority), z.id));
        for z in order {
            for y in z.min[1]..=z.max[1] {
                for zz in z.min[2]..=z.max[2] {
                    for x in z.min[0]..=z.max[0] {
                        let p = IVec3::new(x, y, zz);
                        if known(world, p).is_some_and(|b| b.chest_tier().is_some()) { return Some(p); }
                    }
                }
            }
        }
        None
    }
}

/// Per-slot item filters from assets/zone_filters.ron; a bad table means no filters.
fn default_filters() -> &'static Vec<Vec<String>> {
    static T: std::sync::LazyLock<Vec<Vec<String>>> =
        std::sync::LazyLock::new(|| ron::from_str(include_str!("../../../../../../assets/zone_filters.ron")).unwrap_or_default());
    &T
}

fn contains(z: &Zone, p: IVec3) -> bool {
    (0..3).all(|i| p[i] >= z.min[i] && p[i] <= z.max[i])
}
