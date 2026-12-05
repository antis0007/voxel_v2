//! Data-driven skeletal clips and texture variants per entity kind (assets/entity_anim.ron).
use glam::IVec3;
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
pub struct Track {
    pub bone: String,
    /// (tick, rotation degrees)
    pub keys: Vec<(u32, (f32, f32, f32))>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Clip {
    pub name: String,
    pub ticks: u32,
    pub looped: bool,
    pub tracks: Vec<Track>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct EntityAnim {
    pub kind: String,
    pub variants: Vec<String>,
    pub clips: Vec<Clip>,
}

const SRC: &str = include_str!("../../../assets/entity_anim.ron");

pub static ENTITY_ANIM: std::sync::LazyLock<Vec<EntityAnim>> = std::sync::LazyLock::new(|| {
    let rows: Vec<EntityAnim> = ron::from_str(SRC).unwrap_or_default();
    rows.into_iter().filter(|r| !r.variants.is_empty() && r.clips.iter().all(|c| c.ticks > 0)).collect()
});

pub fn find(kind: &str) -> Option<&'static EntityAnim> {
    ENTITY_ANIM.iter().find(|r| r.kind == kind).or_else(|| ENTITY_ANIM.iter().find(|r| r.kind == "default"))
}

/// Seeded variant index from position and kind; no wall clock.
pub fn variant_index(kind: &str, pos: IVec3, count: usize) -> usize {
    if count == 0 {
        return 0;
    }
    let mut h: u64 = 0xcbf29ce484222325;
    for b in kind.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    for v in [pos.x, pos.y, pos.z] {
        h = (h ^ (v as u32 as u64)).wrapping_mul(0x100000001b3);
        h ^= h >> 29;
    }
    (h % count as u64) as usize
}

/// Seeded texture variant name for a kind at a position (falls back to the default kind).
pub fn variant_name(kind: &str, pos: IVec3) -> Option<&'static str> {
    let a = find(kind)?;
    a.variants.get(variant_index(kind, pos, a.variants.len())).map(|s| s.as_str())
}

/// Bone rotation for a kind's named clip at a sim tick (falls back to the default kind).
pub fn pose(kind: &str, clip: &str, bone: &str, tick: u32) -> Option<(f32, f32, f32)> {
    let c = find(kind)?.clips.iter().find(|c| c.name == clip)?;
    sample(c, bone, tick)
}

/// Linearly sampled bone rotation at a sim tick.
pub fn sample(clip: &Clip, bone: &str, tick: u32) -> Option<(f32, f32, f32)> {
    let t = clip.tracks.iter().find(|t| t.bone == bone)?;
    let tick = if clip.looped { tick % clip.ticks } else { tick.min(clip.ticks) };
    let mut prev = *t.keys.first()?;
    for &k in &t.keys {
        if k.0 >= tick {
            let span = (k.0 - prev.0).max(1) as f32;
            let f = if k.0 == prev.0 { 1.0 } else { (tick - prev.0) as f32 / span };
            let l = |a: f32, b: f32| a + (b - a) * f;
            return Some((l(prev.1 .0, k.1 .0), l(prev.1 .1, k.1 .1), l(prev.1 .2, k.1 .2)));
        }
        prev = k;
    }
    Some(prev.1)
}
