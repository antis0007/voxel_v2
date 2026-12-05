//! Shared authored spell schema. Native behavior remains in the game.
//! Runtime and authoring tools load through `parse`, not raw RON decoding.

pub use crate::spell_validation::{Diagnostic, MAX_CAST_OPS, SpellOp, compile_deck, parse, validate};

/// What a spell is, for the evaluator and the wand palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Class {
    /// Fires a bolt that flies and impacts.
    Projectile,
    /// A card that changes the next bolt, or the deck's control flow.
    Modifier,
    /// A growth or summon effect delivered by a Touch or a trigger.
    Effect,
    /// Utility casts, delivery cards and the empty slot.
    Other,
}

/// What a wand must be (or what rare magic must be found) to hold a spell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Unlock {
    /// Any wand.
    FirstWand,
    /// A second-tier wand, or any rare-magic progress.
    SecondWandOrRare,
    /// A third-tier wand, or two rare-magic discoveries.
    ThirdWandOrTwoRare,
    /// A third-tier wand.
    ThirdWand,
    /// Only the spell's own rare-magic bit (reliquary spells).
    RareBit,
    /// Never holdable: the empty slot.
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Palette {
    Bolts,
    Effects,
    Summons,
    ShotMods,
    Elements,
    Program,
    Concentration,
    Hidden,
}

impl Palette {
    pub const TABS: [(Self, &'static str); 7] = [
        (Self::Bolts, "Bolts"),
        (Self::Effects, "Effects"),
        (Self::Summons, "Summons"),
        (Self::ShotMods, "Shot mods"),
        (Self::Elements, "Elements"),
        (Self::Program, "Program"),
        (Self::Concentration, "Concentration"),
    ];
}

/// Elemental status a data op may apply; the app maps it to its own enum.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ElementName {
    Fire,
    Shock,
    Toxic,
    Wet,
    Frost,
}

/// Boolean shot flags a data op may switch on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ShotFlag {
    Homing,
    Orbit,
    Bore,
    Trail,
    Volatile,
    Siphon,
    Chain,
    Shrapnel,
    Reverse,
    Fork,
    Explosive,
    Crit,
}

/// One data-driven shot modifier step; steps apply in list order, caps clamp after each.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ShotOp {
    /// (amount, cap)
    DamageAdd(f32, f32),
    /// (factor, min, max)
    DamageMul(f32, f32, f32),
    /// (factor, min, max)
    SpeedMul(f32, f32, f32),
    /// (factor, max)
    LifeMul(f32, f32),
    /// (amount, max)
    Bounces(u8, u8),
    /// (amount, max)
    Pierce(u8, u8),
    /// (amount, max)
    Phase(u8, u8),
    /// (amount, max)
    Gravity(f32, f32),
    Radius(f32),
    Path(u8),
    Element(ElementName),
    Flag(ShotFlag),
}

impl ShotOp {
    /// True when every number is finite and every cap is nonnegative.
    pub fn is_valid(&self) -> bool {
        let ok = |v: &[f32]| v.iter().all(|x| x.is_finite());
        match *self {
            Self::DamageAdd(a, c) => ok(&[a, c]) && c >= 0.0,
            Self::DamageMul(f, lo, hi) | Self::SpeedMul(f, lo, hi) => ok(&[f, lo, hi]) && lo >= 0.0 && hi >= lo,
            Self::LifeMul(f, m) => ok(&[f, m]) && m >= 0.0,
            Self::Gravity(a, m) => ok(&[a, m]) && m >= 0.0,
            Self::Radius(r) => ok(&[r]) && r > 0.0,
            _ => true,
        }
    }
}

/// Most ops one spell row may list.
pub const MAX_SHOT_OPS: usize = 8;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SpellDef<A, Text = String> {
    pub id: u32,
    pub name: Text,
    /// Badge shown on the hover card ("PROJECTILE", "MODIFIER", ...).
    pub tag: Text,
    pub color: [f32; 3],
    pub cost: f32,
    pub cooldown: f32,
    pub cast_delay: f32,
    pub recharge: f32,
    pub spread: f32,
    pub damage: f32,
    pub speed: f32,
    pub audio: (A, f32),
    pub class: Class,
    pub unlock: Unlock,
    pub palette: Palette,
    /// Optional burst modifiers; omitted in data means no change.
    #[serde(default)]
    pub burst: BurstMod,
    /// Data-driven shot behaviour applied in order by the deck evaluator.
    #[serde(default)]
    pub ops: Vec<ShotOp>,
    /// Element tag for codex grouping; omitted means untagged.
    #[serde(default)]
    pub element: Option<SpellElement>,
}

/// Element a spell belongs to (display/grouping only).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SpellElement {
    Fire,
    Ice,
    Earth,
    Lightning,
    Water,
    Air,
    Poison,
    Light,
    Dark,
    Arcane,
    Nature,
}

/// Composable multipliers/offsets a modifier spell applies to the next burst.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BurstMod {
    pub damage_mul: f32,
    pub speed_mul: f32,
    pub spread_add: f32,
    pub extra_pellets: u32,
}

impl Default for BurstMod {
    fn default() -> Self {
        Self { damage_mul: 1.0, speed_mul: 1.0, spread_add: 0.0, extra_pellets: 0 }
    }
}

impl BurstMod {
    /// Stack another modifier onto this one: multipliers multiply, offsets add.
    pub fn stack(self, o: BurstMod) -> BurstMod {
        BurstMod {
            damage_mul: self.damage_mul * o.damage_mul,
            speed_mul: self.speed_mul * o.speed_mul,
            spread_add: self.spread_add + o.spread_add,
            extra_pellets: self.extra_pellets.saturating_add(o.extra_pellets),
        }
    }
}

/// Intern only accepted runtime rows. Authoring drafts retain ordinary owned strings.
impl<A> SpellDef<A> {
    pub fn into_runtime(self) -> SpellDef<A, &'static str> {
        SpellDef {
            id: self.id,
            name: Box::leak(self.name.into_boxed_str()),
            tag: Box::leak(self.tag.into_boxed_str()),
            color: self.color,
            cost: self.cost,
            cooldown: self.cooldown,
            cast_delay: self.cast_delay,
            recharge: self.recharge,
            spread: self.spread,
            damage: self.damage,
            speed: self.speed,
            audio: self.audio,
            class: self.class,
            unlock: self.unlock,
            palette: self.palette,
            burst: self.burst,
            ops: self.ops,
            element: self.element,
        }
    }
}
