//! Regional aura field (chunk-aura model). Integer, fixed-step; no wall clock.
use std::sync::LazyLock;

#[derive(serde::Deserialize)]
pub struct Dials {
    pub region_chunks: i32,
    pub base_cap: u32,
    pub regen_interval_ticks: u64,
    pub regen_per_interval: u32,
    pub draw_floor: u32,
    pub max_regions: usize,
}

pub static DIALS: LazyLock<Dials> = LazyLock::new(|| {
    let d: Dials = ron::from_str(include_str!("../../../assets/aura.ron"))
        .unwrap_or_else(|error| panic!("assets/aura.ron: {error}"));
    assert!(d.region_chunks > 0 && d.regen_interval_ticks > 0 && d.max_regions > 0, "assets/aura.ron: invalid dials");
    d
});

/// Aura level of one region, `0..=base`. `base` is the regional cap.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Region {
    pub level: u32,
    pub base: u32,
}

impl Region {
    pub fn full(base: u32) -> Self {
        let base = base.min(DIALS.base_cap);
        Self { level: base, base }
    }
    /// Draw up to `want`; never below the floor. Returns the amount taken.
    pub fn draw(&mut self, want: u32) -> u32 {
        let take = want.min(self.level.saturating_sub(DIALS.draw_floor));
        self.level -= take;
        take
    }
    /// Fixed-step regen: one quota on each interval boundary, capped at base.
    pub fn tick(&mut self, tick: u64) {
        if tick % DIALS.regen_interval_ticks == 0 {
            self.level = self.level.saturating_add(DIALS.regen_per_interval).min(self.base);
        }
    }
    /// 8 bytes little-endian: level, base.
    pub fn encode(&self) -> [u8; 8] {
        let mut b = [0; 8];
        b[..4].copy_from_slice(&self.level.to_le_bytes());
        b[4..].copy_from_slice(&self.base.to_le_bytes());
        b
    }
    /// Rejects short or out-of-range input.
    pub fn decode(b: &[u8]) -> Option<Self> {
        let level = u32::from_le_bytes(b.get(..4)?.try_into().ok()?);
        let base = u32::from_le_bytes(b.get(4..8)?.try_into().ok()?);
        (base <= DIALS.base_cap && level <= base).then_some(Self { level, base })
    }
}

/// Sparse set of regions; absent regions are implicitly full at `default_base`.
#[derive(Default, Clone, Debug)]
pub struct Field {
    pub regions: std::collections::BTreeMap<(i32, i32), Region>,
}

impl Field {
    /// Draw from the region holding `chunk`. Refused when the region cap is reached.
    pub fn draw(&mut self, chunk: (i32, i32), want: u32, default_base: u32) -> u32 {
        let key = region_of(chunk);
        if !self.regions.contains_key(&key) && self.regions.len() >= DIALS.max_regions {
            return 0;
        }
        self.regions.entry(key).or_insert_with(|| Region::full(default_base)).draw(want)
    }
    /// Fixed-step regen of every touched region; fully regenerated ones are dropped.
    pub fn tick(&mut self, tick: u64) {
        for r in self.regions.values_mut() {
            r.tick(tick);
        }
        self.regions.retain(|_, r| r.level < r.base);
    }
    pub fn level(&self, chunk: (i32, i32), default_base: u32) -> u32 {
        self.regions.get(&region_of(chunk)).map_or(default_base.min(DIALS.base_cap), |r| r.level)
    }
    /// Count (u32 LE) then per region x, z (i32 LE) and 8 Region bytes.
    pub fn encode(&self) -> Vec<u8> {
        let mut v = (self.regions.len() as u32).to_le_bytes().to_vec();
        for (k, r) in &self.regions {
            v.extend(k.0.to_le_bytes());
            v.extend(k.1.to_le_bytes());
            v.extend(r.encode());
        }
        v
    }
    pub fn decode(b: &[u8]) -> Option<Self> {
        let n = u32::from_le_bytes(b.get(..4)?.try_into().ok()?) as usize;
        if n > DIALS.max_regions || b.len() != 4 + n * 16 {
            return None;
        }
        let mut f = Self::default();
        for i in 0..n {
            let o = 4 + i * 16;
            let x = i32::from_le_bytes(b[o..o + 4].try_into().ok()?);
            let z = i32::from_le_bytes(b[o + 4..o + 8].try_into().ok()?);
            f.regions.insert((x, z), Region::decode(&b[o + 8..o + 16])?);
        }
        Some(f)
    }
}

/// Region coordinate of a chunk coordinate.
pub fn region_of(chunk: (i32, i32)) -> (i32, i32) {
    (chunk.0.div_euclid(DIALS.region_chunks), chunk.1.div_euclid(DIALS.region_chunks))
}
