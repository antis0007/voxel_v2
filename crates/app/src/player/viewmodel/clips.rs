//! Held-item clips loaded from `assets/viewmodel_clips.ron`.
//! Melee and mining time their hits from the impact markers, so drawn contact and the hit agree.
use glam::{Quat, Vec3};
use serde::Deserialize;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU32, Ordering};

const CLIPS_RON: &str = include_str!("../../../../../assets/viewmodel_clips.ron");

/// Shape of the motion into a key.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
pub enum Ease {
    Linear,
    /// Accelerates into the key: a cut still gathering speed at contact.
    In,
    /// Settles into the key: a wind-up that slows as it loads.
    Out,
    #[default]
    InOut,
}

impl Ease {
    fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => t,
            Self::In => t * t * t,
            Self::Out => 1.0 - (1.0 - t).powi(3),
            Self::InOut => t * t * (3.0 - 2.0 * t),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    pub t: f32,
    #[serde(default)]
    pub offset: [f32; 3],
    #[serde(default)]
    pub turn: [f32; 3],
    #[serde(default)]
    pub ease: Ease,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Clip {
    pub duration: f32,
    #[serde(default)]
    pub impact: Option<f32>,
    #[serde(default)]
    pub looped: bool,
    pub keys: Vec<Key>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Table {
    idle: Clip,
    equip: Clip,
    forehand: Clip,
    backhand: Clip,
    overhead: Clip,
    heavy_forehand: Clip,
    heavy_backhand: Clip,
    heavy_slam: Clip,
    item_forehand: Clip,
    item_backhand: Clip,
    item_finisher: Clip,
    haft_forehand: Clip,
    haft_backhand: Clip,
    haft_finisher: Clip,
    punch_jab: Clip,
    punch_cross: Clip,
    punch_hook: Clip,
    chop: Clip,
    #[serde(rename = "use")]
    use_item: Clip,
    #[serde(default)]
    walk: Option<Clip>,
    #[serde(default)]
    sprint: Option<Clip>,
    #[serde(default)]
    cast_hold: Option<Clip>,
    #[serde(default)]
    rapid_fire: Option<Clip>,
}

/// Looping recoil kick for a held wand with a short cast cycle, when the table defines one.
pub fn rapid_fire_clip() -> Option<&'static Clip> {
    TABLE.rapid_fire.as_ref()
}

/// Looping sway played while a wand cast is held, when the table defines one.
pub fn cast_hold_clip() -> Option<&'static Clip> {
    TABLE.cast_hold.as_ref()
}

/// Looping walk or sprint clip, when the table defines one.
pub fn move_clip(sprint: bool) -> Option<&'static Clip> {
    if sprint { TABLE.sprint.as_ref() } else { TABLE.walk.as_ref() }
}

static TABLE: LazyLock<Table> = LazyLock::new(|| {
    ron::from_str(CLIPS_RON).unwrap_or_else(|error| panic!("invalid assets/viewmodel_clips.ron: {error}"))
});

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Name {
    Idle, Equip, Forehand, Backhand, Overhead, HeavyForehand, HeavyBackhand, HeavySlam,
    ItemForehand, ItemBackhand, ItemFinisher, HaftForehand, HaftBackhand, HaftFinisher, PunchJab, PunchCross, PunchHook, Chop, Use,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MeleeStyle {
    Weapon,
    Hafted,
    Close,
    /// Empty hand: straight punches driven at the crosshair.
    Bare,
}

impl Name {
    #[cfg(test)]
    pub const ALL: [Self; 19] = [
        Self::Idle, Self::Equip, Self::Forehand, Self::Backhand, Self::Overhead,
        Self::HeavyForehand, Self::HeavyBackhand, Self::HeavySlam,
        Self::ItemForehand, Self::ItemBackhand, Self::ItemFinisher,
        Self::HaftForehand, Self::HaftBackhand, Self::HaftFinisher,
        Self::PunchJab, Self::PunchCross, Self::PunchHook, Self::Chop, Self::Use,
    ];

    pub fn clip(self) -> &'static Clip {
        let t = &*TABLE;
        match self {
            Self::Idle => &t.idle,
            Self::Equip => &t.equip,
            Self::Forehand => &t.forehand,
            Self::Backhand => &t.backhand,
            Self::Overhead => &t.overhead,
            Self::HeavyForehand => &t.heavy_forehand,
            Self::HeavyBackhand => &t.heavy_backhand,
            Self::HeavySlam => &t.heavy_slam,
            Self::ItemForehand => &t.item_forehand,
            Self::ItemBackhand => &t.item_backhand,
            Self::ItemFinisher => &t.item_finisher,
            Self::HaftForehand => &t.haft_forehand,
            Self::HaftBackhand => &t.haft_backhand,
            Self::HaftFinisher => &t.haft_finisher,
            Self::PunchJab => &t.punch_jab,
            Self::PunchCross => &t.punch_cross,
            Self::PunchHook => &t.punch_hook,
            Self::Chop => &t.chop,
            Self::Use => &t.use_item,
        }
    }

    /// Combo step 1 is a forehand, 2 a backhand, 3 the overhead finisher.
    /// Hammers play the slow heavy set in the same order, ending on a slam.
    pub fn stroke(backswing: bool, finisher: bool, heavy: bool) -> Self {
        match (heavy, finisher, backswing) {
            (false, true, _) => Self::Overhead,
            (false, false, true) => Self::Backhand,
            (false, false, false) => Self::Forehand,
            (true, true, _) => Self::HeavySlam,
            (true, false, true) => Self::HeavyBackhand,
            (true, false, false) => Self::HeavyForehand,
        }
    }

    pub(super) fn presentation(self, time: f32, style: MeleeStyle) -> Pose {
        let source = self.clip();
        let name = match (self, style) {
            (Self::Forehand | Self::HeavyForehand, MeleeStyle::Close) => Self::ItemForehand,
            (Self::Backhand | Self::HeavyBackhand, MeleeStyle::Close) => Self::ItemBackhand,
            (Self::Overhead | Self::HeavySlam, MeleeStyle::Close) => Self::ItemFinisher,
            (Self::Forehand | Self::HeavyForehand, MeleeStyle::Hafted) => Self::HaftForehand,
            (Self::Backhand | Self::HeavyBackhand, MeleeStyle::Hafted) => Self::HaftBackhand,
            (Self::Overhead | Self::HeavySlam, MeleeStyle::Hafted) => Self::HaftFinisher,
            (Self::Forehand | Self::HeavyForehand, MeleeStyle::Bare) => Self::PunchJab,
            (Self::Backhand | Self::HeavyBackhand, MeleeStyle::Bare) => Self::PunchCross,
            (Self::Overhead | Self::HeavySlam, MeleeStyle::Bare) => Self::PunchHook,
            _ => self,
        };
        let clip = name.clip();
        let (Some(from), Some(to)) = (source.impact, clip.impact) else { return clip.sample(time) };
        let time = if time.is_finite() { time.clamp(0.0, source.duration) } else { 0.0 };
        if self == Self::Chop { return clip.sample_stroke(time); }
        // Retarget each half independently so an alternate strike still lands at gameplay contact.
        let at = if time <= from {
            time / from * to
        } else {
            to + (time - from) / (source.duration - from) * (clip.duration - to)
        };
        let mut pose = clip.sample_stroke(at);
        let blend = (at.min(clip.duration - at) / 0.065).clamp(0.0, 1.0);
        pose.strike = Ease::InOut.apply(blend);
        pose
    }

    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "idle" => Self::Idle,
            "equip" => Self::Equip,
            "forehand" => Self::Forehand,
            "backhand" => Self::Backhand,
            "overhead" => Self::Overhead,
            "heavy_forehand" => Self::HeavyForehand,
            "heavy_backhand" => Self::HeavyBackhand,
            "heavy_slam" => Self::HeavySlam,
            "item_forehand" => Self::ItemForehand,
            "item_backhand" => Self::ItemBackhand,
            "item_finisher" => Self::ItemFinisher,
            "haft_forehand" => Self::HaftForehand,
            "haft_backhand" => Self::HaftBackhand,
            "haft_finisher" => Self::HaftFinisher,
            "punch_jab" => Self::PunchJab,
            "punch_cross" => Self::PunchCross,
            "punch_hook" => Self::PunchHook,
            "chop" => Self::Chop,
            "use" => Self::Use,
            _ => return None,
        })
    }
}

/// Offset in metres (right, up, forward) and a turn about camera axes, both about the hold point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub offset: Vec3,
    pub rotation: Quat,
    /// Blend from the carry sleeve to the reaching sleeve through a melee stroke.
    pub strike: f32,
}

impl Default for Pose {
    fn default() -> Self { Self { offset: Vec3::ZERO, rotation: Quat::IDENTITY, strike: 0.0 } }
}

impl Pose {
    pub fn then(self, other: Self) -> Self {
        Self { offset: self.offset + other.offset, rotation: self.rotation * other.rotation, strike: other.strike }
    }

    fn of(key: &Key) -> Self {
        Self { offset: Vec3::from_array(key.offset), rotation: Quat::from_scaled_axis(Vec3::from_array(key.turn)), strike: 0.0 }
    }
}

impl Clip {
    /// Impact as a fraction of the clip, so contact scales with swing speed.
    pub fn impact_fraction(&self) -> f32 {
        self.impact.map_or(0.0, |at| at / self.duration)
    }

    pub fn sample(&self, t: f32) -> Pose {
        let Some(last) = self.keys.len().checked_sub(1) else { return Pose::default() };
        let t = if !t.is_finite() { 0.0 } else if self.looped { t.rem_euclid(self.duration) } else { t.clamp(0.0, self.duration) };
        let b = self.keys.partition_point(|k| k.t <= t).min(last);
        let a = b.saturating_sub(1);
        let (ka, kb) = (&self.keys[a], &self.keys[b]);
        let span = kb.t - ka.t;
        let mix = if span > 0.0 { kb.ease.apply((t - ka.t) / span) } else { 1.0 };
        let (pa, pb) = (Pose::of(ka), Pose::of(kb));
        Pose { offset: pa.offset.lerp(pb.offset, mix), rotation: pa.rotation.slerp(pb.rotation, mix), strike: 0.0 }
    }

    /// Keep velocity continuous through contact and direction changes on stroke
    /// keys. A bounded tangent keeps the wrist inside the authored arc.
    fn sample_stroke(&self, t: f32) -> Pose {
        if self.keys.len() < 2 { return self.sample(t); }
        let end = self.keys.partition_point(|key| key.t <= t).clamp(1, self.keys.len() - 1);
        let start = end - 1;
        let span = self.keys[end].t - self.keys[start].t;
        let u = ((t - self.keys[start].t) / span).clamp(0.0, 1.0);
        let u2 = u * u;
        let u3 = u2 * u;
        let curve = |value: fn(&Key) -> [f32; 3]| {
            let at = |i| Vec3::from_array(value(&self.keys[i]));
            let tangent = |i: usize| {
                if i == 0 || i + 1 == self.keys.len() { return Vec3::ZERO; }
                let before = (at(i) - at(i - 1)) / (self.keys[i].t - self.keys[i - 1].t);
                let after = (at(i + 1) - at(i)) / (self.keys[i + 1].t - self.keys[i].t);
                before.max(Vec3::ZERO).min(after.max(Vec3::ZERO))
                    + before.min(Vec3::ZERO).max(after.min(Vec3::ZERO))
            };
            at(start).lerp(at(end), 3.0 * u2 - 2.0 * u3)
                + span * (tangent(start) * (u3 - 2.0 * u2 + u) + tangent(end) * (u3 - u2))
        };
        Pose {
            offset: curve(|key| key.offset),
            rotation: Quat::from_scaled_axis(curve(|key| key.turn)),
            strike: 0.0,
        }
    }
}

/// How much longer the heavy three-stroke combo takes than the sword combo. Hammer hits are
/// scaled by this, so damage per second matches the sword clips while each hit lands harder.
pub fn heavy_damage_scale() -> f32 {
    let cycle = |a: Name, b: Name, c: Name| a.clip().duration + b.clip().duration + c.clip().duration;
    cycle(Name::HeavyForehand, Name::HeavyBackhand, Name::HeavySlam)
        / cycle(Name::Forehand, Name::Backhand, Name::Overhead)
}

/// Shot index the benchmark capture loop publishes, so a stepped review shows one step per image.
pub static REVIEW_FRAME: AtomicU32 = AtomicU32::new(0);

/// Benchmark runs pin a clip with `VOXEL_REVIEW_CLIP=<name>[:seconds]`. Without seconds the clip
/// advances `VOXEL_REVIEW_CLIP_STEP` seconds (default 1/60) per captured frame and repeats.
pub fn review() -> Option<(Name, f32)> {
    static REVIEW: LazyLock<Option<(Name, Option<f32>, f32)>> = LazyLock::new(|| {
        if !std::env::args().any(|a| a.starts_with("--benchmark-")) { return None; }
        let raw = std::env::var("VOXEL_REVIEW_CLIP").ok()?;
        let (name, at) = raw.split_once(':').map_or((raw.as_str(), None), |(n, t)| (n, t.parse().ok()));
        let step = std::env::var("VOXEL_REVIEW_CLIP_STEP").ok().and_then(|s| s.parse().ok())
            .filter(|s: &f32| s.is_finite() && *s > 0.0).unwrap_or(1.0 / 60.0);
        Some((Name::parse(name)?, at, step))
    });
    let (name, at, step) = (*REVIEW)?;
    let frames = (name.clip().duration / step).floor() as u32 + 1;
    Some((name, at.unwrap_or_else(|| (REVIEW_FRAME.load(Ordering::Relaxed) % frames) as f32 * step)))
}

#[cfg(test)]
mod tests;
