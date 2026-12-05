//! Creature families, shared stats and articulated presentation rigs.
//!
//! Gameplay identity stays on `Enemy.kind`; this module owns the one place that
//! answers what a family is called, how large it is, how it moves and what its
//! body looks like. Models are built from local metres and only rotated by the
//! outer `Enemy::model` pass, so animation never changes collision or save state.

use super::Enemy;
use crate::world::inventory::Item;
use crate::mesh::models::Model;
use glam::{Quat, Vec3};

/// Names only: guidance can explain a drop without revealing unobserved locations.
pub fn drop_sources(item: Item) -> Vec<&'static str> {
    if item == Item::Block(crate::world::BlockId::KilnScale) {
        return species(super::rewards::KILN_CRAWLER).map(|species| vec![species.name]).unwrap_or_default();
    }
    SPECIES.iter().filter(|(_,s)|s.drops.iter().any(|d|d.item==item && d.max>0))
        .map(|(_,s)|s.name).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Role {
    Skirmisher,
    Defender,
    Flyer,
    Rooted,
    Grazer,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Species {
    #[serde(deserialize_with = "leak")]
    pub name: &'static str,
    pub role: Role,
    /// Reuse one of the authored resource-animal bodies for a custom grazer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animal_body: Option<u32>,
    /// Calm until hurt; never selected for hostile night spawns.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub neutral: bool,
    /// Optional marine behaviour family (rule `marine_families`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub family: Option<super::claw_family::Family>,
    pub health: f32,
    /// Physical body height in metres; `free()` reserves this volume.
    pub body_height: f32,
    pub body_width: f32,
    pub center_height: f32,
    pub tall: bool,
    pub flying: bool,
    pub brawler: bool,
    pub speed: f32,
    pub attack_range: f32,
    pub windup: f32,
    pub cooldown: f32,
    /// Weight among night spawns; 0 never rises after dark.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub night: u8,
    /// Bodies that rise together; 0 and 1 both mean one body per spawn.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub pack: u8,
    /// Loses health every spawn pass spent under open daylight.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub burns: bool,
    /// Food that readies a grazer to breed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub food: Option<Item>,
    /// Replaces raw meat drops when killed while burning (rule `kill_method_yields`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cooked: Option<Item>,
    /// Stacks left on death; counts roll per identity between `min` and `max`.
    #[serde(default, skip_serializing_if = "no_drops", deserialize_with = "leak_drops")]
    pub drops: &'static [Drop],
    /// Fibre cut by shears from a grown grazer; the fleece then regrows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shear: Option<Drop>,
    /// Laid by a grown herd member once per regrowth, on the ground under it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lays: Option<Drop>,
    /// Damage of one generic melee hit; kinds without it keep their coded value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub melee: Option<f32>,
    /// Multiplier on every hit taken (below 1 resists); absent is neutral.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resist: Option<f32>,
    /// Extra multipliers per damage kind [fire, frost, shock, toxic]; absent is neutral.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_resist: Option<[f32; 4]>,
    /// Left only when a dagger lands the killing blow; crafts this mob's seed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chunk: Option<Drop>,
    /// Counts as a boss: boss bar and phase music follow its health fraction.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub boss: bool,
    /// Optional weighted pool rolled once per death in addition to `drops`.
    #[serde(default, skip_serializing_if = "no_pool", deserialize_with = "leak_pool")]
    pub pool: &'static [DropTable],
}

/// One weighted pool entry: a flat drop, or a nested pool rolled by weight.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum DropTable {
    Flat { weight: u32, drop: Drop },
    Pool { weight: u32, entries: Vec<DropTable> },
    /// A shared pool from `assets/loot_pools.ron`, looked up by name.
    Named { weight: u32, name: String },
}

impl DropTable {
    fn weight(&self) -> u32 {
        match self {
            DropTable::Flat { weight, .. } | DropTable::Pool { weight, .. } | DropTable::Named { weight, .. } => *weight,
        }
    }
}

/// `(name, entries)` shared pools from `assets/loot_pools.ron`; empty by default.
static NAMED_POOLS: std::sync::LazyLock<Vec<(String, Vec<DropTable>)>> = std::sync::LazyLock::new(|| {
    ron::from_str(include_str!("../../../../../assets/loot_pools.ron")).unwrap_or_else(|error| {
        eprintln!("assets/loot_pools.ron: {error}");
        Vec::new()
    })
});

fn no_pool(d: &&'static [DropTable]) -> bool {
    d.is_empty()
}

fn leak_pool<'de, D: serde::Deserializer<'de>>(d: D) -> Result<&'static [DropTable], D::Error> {
    <Vec<DropTable> as serde::Deserialize>::deserialize(d).map(|v| &*Box::leak(v.into_boxed_slice()))
}

/// Walks `entries` by weight with a positional hash; depth is bounded.
pub fn roll_table(entries: &[DropTable], seed: u32, salt: u32) -> Option<(Item, u32)> {
    let mut entries = entries;
    let mut h = engine_core::hash::hash_u32(seed ^ salt.wrapping_mul(0x9e37_79b9) ^ 0x1656_67b1);
    for _ in 0..8 {
        let total: u32 = entries.iter().map(|e| e.weight()).fold(0, u32::saturating_add);
        if total == 0 { return None; }
        let mut pick = h % total;
        h = engine_core::hash::hash_u32(h ^ 0x27d4_eb2f);
        let chosen = entries.iter().find(|e| {
            let w = e.weight();
            if pick < w { true } else { pick -= w; false }
        })?;
        match chosen {
            DropTable::Flat { drop, .. } => {
                let count = drop.min + h % (drop.max.saturating_sub(drop.min) + 1);
                return (count > 0).then_some((drop.item, count));
            }
            DropTable::Pool { entries: inner, .. } => entries = inner,
            DropTable::Named { name, .. } => {
                match NAMED_POOLS.iter().find(|(n, _)| n == name) {
                    Some((_, inner)) => entries = inner,
                    None => return None,
                }
            }
        }
    }
    None
}

/// Rolls the dagger-only chunk of a killed `kind`; `None` without a row or on a zero roll.
pub fn dagger_chunk(kind: u32, seed: u32, slot: u32) -> Option<(Item, u32)> {
    let chunk = species(kind)?.chunk?;
    let h = engine_core::hash::hash_u32(seed ^ slot.wrapping_mul(0x85eb_ca6b) ^ 0xc2b2_ae35);
    let count = chunk.min + h % (chunk.max.saturating_sub(chunk.min) + 1);
    (count > 0).then_some((chunk.item, count))
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Drop {
    pub item: Item,
    pub min: u32,
    pub max: u32,
}

fn is_zero(v: &u8) -> bool {
    *v == 0
}

fn no_drops(d: &&'static [Drop]) -> bool {
    d.is_empty()
}

fn leak_drops<'de, D: serde::Deserializer<'de>>(d: D) -> Result<&'static [Drop], D::Error> {
    <Vec<Drop> as serde::Deserialize>::deserialize(d).map(|v| &*Box::leak(v.into_boxed_slice()))
}

/// First kind the Axiom dev panel gives a new species (`quick-balance.mjs`).
/// Below it every kind is authored in code; from it on the row is the whole
/// definition, so a deleted row must not break saves or spawn tables.
pub const FIRST_GENERATED: u32 = 1000;

pub fn generated(kind: u32) -> bool {
    kind >= FIRST_GENERATED
}

/// Rule breaks in one row that play would only reveal later. `just test`
/// runs this over the table, so a hand-written, panel-made or agent-made
/// species is checked the same way before anyone plays it.
pub fn row_problems(kind: u32, s: &Species) -> Vec<String> {
    let mut out = Vec::new();
    let mut bad = |problem: &str| out.push(format!("kind {kind} ({}): {problem}", s.name));
    if s.name.trim().is_empty() { bad("empty name"); }
    if !(s.health.is_finite() && s.health > 0.0) { bad("health must be above 0"); }
    let sizes = [s.body_height, s.body_width];
    if sizes.iter().any(|v| !(v.is_finite() && *v > 0.0)) { bad("body size must be above 0"); }
    if !(0.0..=s.body_height).contains(&s.center_height) { bad("center height outside the body"); }
    let timing = [s.speed, s.attack_range, s.windup, s.cooldown];
    if timing.iter().any(|v| !(v.is_finite() && *v >= 0.0)) { bad("speed, range and timing must be 0 or more"); }
    for d in s.drops.iter().chain(s.shear.iter()).chain(s.lays.iter()).chain(s.chunk.iter()) {
        if d.min > d.max || d.max > 64 { bad("a yield needs min <= max <= 64"); }
    }
    match s.melee {
        Some(_) if !s.brawler => bad("melee needs brawler: true"),
        Some(v) if !(v.is_finite() && v > 0.0) => bad("melee must be above 0"),
        _ => {}
    }
    let husbandry = s.food.is_some() || s.shear.is_some() || s.lays.is_some();
    if husbandry && s.role != Role::Grazer { bad("food, shear and lays need role Grazer"); }
    if s.shear.is_some() && s.lays.is_some() { bad("shear and lays share one regrowth timer"); }
    match s.animal_body {
        Some(_) if !generated(kind) => bad("animal_body is only for generated kinds"),
        Some(_) if s.role != Role::Grazer => bad("animal_body needs role Grazer"),
        Some(body) if generated(body) || !super::fauna::is_kind(body) => bad("animal_body names no authored animal"),
        None if generated(kind) && s.role == Role::Grazer => bad("a generated grazer needs animal_body"),
        _ => {}
    }
    out
}

/// The first proven families. Kinds 2, 3, 6–9 keep their existing definitions
/// and presentation until they receive the same authored treatment.
pub fn species(kind: u32) -> Option<&'static Species> {
    SPECIES.iter().find(|(k, _)| *k == kind).map(|(_, s)| s)
}

const SPECIES_RON: &str = include_str!("../../../../../assets/bestiary.ron");
/// `(enemy kind, species)` rows from `assets/bestiary.ron`. Kinds without a
/// row keep their older hard-coded presentation.
pub static SPECIES: std::sync::LazyLock<Vec<(u32, Species)>> = std::sync::LazyLock::new(|| {
    ron::from_str(SPECIES_RON).unwrap_or_else(|error| panic!("assets/bestiary.ron: {error}"))
});

/// Stats for kinds that predate `bestiary.ron`, from `assets/legacy_kinds.ron`.
#[derive(serde::Deserialize)]
pub struct LegacyKind {
    #[serde(default)]
    pub name: Option<String>,
    pub health: Option<f32>,
    pub tall: bool,
    pub flying: bool,
    pub brawler: bool,
    pub body_height: f32,
    pub body_half_width: f32,
}
static LEGACY: std::sync::LazyLock<Vec<(u32, LegacyKind)>> = std::sync::LazyLock::new(|| {
    ron::from_str(include_str!("../../../../../assets/legacy_kinds.ron")).unwrap_or_else(|error| {
        eprintln!("assets/legacy_kinds.ron: {error}");
        Vec::new()
    })
});
pub fn legacy(kind: u32) -> Option<&'static LegacyKind> {
    LEGACY.iter().find(|(k, _)| *k == kind).map(|(_, s)| s)
}

const CHEST_RON: &str = include_str!("../../../../../assets/chest_loot.ron");
/// `(city cache index, pool)` rows from `assets/chest_loot.ron`; empty by default.
static CHEST_POOLS: std::sync::LazyLock<Vec<(u32, Vec<DropTable>)>> = std::sync::LazyLock::new(|| {
    ron::from_str(CHEST_RON).unwrap_or_else(|error| {
        eprintln!("assets/chest_loot.ron: {error}");
        Vec::new()
    })
});

/// Extra weighted stack for a city cache of `index`, rolled by positional hash.
pub fn chest_roll(index: u32, seed: u32, salt: u32) -> Option<(Item, u32)> {
    let (_, pool) = CHEST_POOLS.iter().find(|(k, _)| *k == index)?;
    roll_table(pool, seed, salt)
}

fn leak<'de, D: serde::Deserializer<'de>>(d: D) -> Result<&'static str, D::Error> {
    <String as serde::Deserialize>::deserialize(d).map(|s| &*Box::leak(s.into_boxed_str()))
}

pub fn name(kind: u32) -> Option<&'static str> {
    species(kind).map(|s| s.name)
}

pub(super) fn has_body(kind: u32) -> bool {
    matches!(kind, 0 | 1 | 4 | 5 | 10..=13 | 15..=32) || super::monsters::is_kind(kind)
        || super::aberrations::tree_roper(kind)
}

/// Animated, articulated body. The caller owns health-bar, affix motes,
/// crouch/flash transforms and yaw; this function only emits local geometry.
pub fn draw_body(e: &Enemy, m: &mut Model, time: f32, wind: f32, hit: [f32; 3]) {
    match e.kind {
        0 => skitterer(e, m, time, wind, hit),
        1 => sentinel(e, m, time, wind, hit),
        4 => moth(e, m, time, wind, hit),
        5 => warden(e, m, time, wind, hit),
        10 => mimic(e, m, time, wind, hit),
        11 => lamprey(e, m, time, wind),
        12 => kiln(e, m, time, wind, hit),
        13 => porter(e, m, time, wind, hit),
        15 => matron(e, m, wind, hit),
        super::robots::SENTRY => super::robots::sentry(e, m, time, wind, hit),
        super::robots::HOUND => super::robots::hound(e, m, time, wind, hit),
        super::mobs::CREEPER => super::mobs::creeper_body(e, m, time, wind, hit),
        super::mobs::SKELETON => super::mobs::skeleton_body(e, m, time, wind, hit),
        20..=25 => super::folklore::body(e, m, time, wind),
        26..=31 => super::aberrations::body(e, m, time, wind),
        super::aberrations::PINE_ROPER | super::aberrations::PALM_ROPER => super::aberrations::body(e, m, time, wind),
        super::monsters::OWLBEAR..=super::monsters::YETI => super::monsters::body(e, m, time, wind),
        32 => security_robot(e, m, time, wind),
        _ => {}
    }
}

fn security_robot(e: &Enemy, m: &mut Model, time: f32, wind: f32) {
    let bob = (time * 3.0 + e.slot as f32).sin() * 0.04;
    let steel = [0.42, 0.47, 0.49];
    let dark = [0.12, 0.16, 0.19];
    let brass = [0.68, 0.46, 0.20];
    let at = |x, y, z| local(e, x, y + bob, z);
    m.material_box(at(0.0, 0.75, 0.0), Vec3::new(0.62, 0.60, 0.42), Quat::IDENTITY, steel, 62.0, 0.0);
    m.material_box(at(0.0, 1.18, -0.04), Vec3::new(0.50, 0.28, 0.34), Quat::IDENTITY, dark, 62.0, 0.0);
    m.cuboid(at(0.0, 1.2, -0.22), Vec3::new(0.32, 0.06, 0.03), Quat::IDENTITY, [0.94, 0.17, 0.08], 0.8);
    for side in [-1.0, 1.0] {
        limb(m, at(side * 0.28, 0.90, 0.0), at(side * 0.42, 0.68, -wind * 0.15),
            at(side * 0.38, 0.60, -0.32 - wind * 0.1), 0.06, brass);
        m.material_box(at(side * 0.38, 0.60, -0.36), Vec3::new(0.15, 0.15, 0.30), Quat::IDENTITY, dark, 62.0, 0.0);
        m.material_box(at(side * 0.27, 0.32, 0.04), Vec3::new(0.20, 0.20, 0.32), Quat::IDENTITY, brass, 62.0, 0.0);
        m.cuboid(at(side * 0.27, 0.20, 0.04), Vec3::new(0.12, 0.04, 0.20), Quat::IDENTITY, [0.2, 0.65, 0.9], 0.5);
    }
}

fn matron(e: &Enemy, m: &mut Model, wind: f32, hit: [f32;3]) {
    let sway = (super::enemy_presentation::gait_phase(e) * 2.0).sin() * 0.04 * e.gait;
    m.material_box(local(e,0.0,0.8,0.0), Vec3::new(1.5,1.4,1.3), Quat::from_rotation_z(sway), [0.3,0.4,0.2], 70.0, 0.0);
    m.material_box(local(e,0.0,1.65-wind*0.2,0.0), Vec3::new(1.1,0.7,0.9), Quat::IDENTITY, hit, 70.0, 0.0);
    for side in [-1.0,1.0] {
        for i in 0..3 {
            let z = i as f32*0.45-0.45;
            limb(m,local(e,side*0.5,0.9,z),local(e,side*0.95,0.5,z+wind*0.3),local(e,side*1.1,0.1,z),0.1,[0.42,0.58,0.32]);
            // Large visible brood sacs contract with the committed cast.
            m.material_box(local(e,side*0.63,1.25,z), Vec3::new(0.45,0.6-wind*0.15,0.35), Quat::IDENTITY, [0.52,0.36,0.52], 70.0, 0.0);
        }
        m.cuboid(local(e,side*0.25,1.8,-0.48),Vec3::splat(0.1),Quat::IDENTITY,[0.9,0.72,0.42],0.2);
    }
}

fn local(e: &Enemy, x: f32, y: f32, z: f32) -> Vec3 {
    e.pos + Vec3::new(x, y, z)
}

/// A two-segment limb. Joints are separate pixels so a leg bends instead of
/// stretching as one beam.
fn limb(m: &mut Model, hip: Vec3, knee: Vec3, foot: Vec3, thickness: f32, color: [f32; 3]) {
    m.material_beam(hip, knee, thickness, color, 70.0);
    m.material_beam(knee, foot, thickness * 0.72, color, 70.0);
    m.material_box(knee, Vec3::splat(thickness * 2.0), Quat::IDENTITY, color, 70.0, 0.0);
}

fn skitterer(e: &Enemy, m: &mut Model, time: f32, wind: f32, hit: [f32; 3]) {
    let bob = (super::enemy_presentation::gait_phase(e) * 7.0).sin().abs() * 0.035 * e.gait;
    let crouch = wind * 0.10;
    let shell = [0.30, 0.34, 0.22];
    let belly = [0.15, 0.19, 0.13];
    m.material_box(local(e, 0.0, 0.34 + bob - crouch, 0.04), Vec3::new(0.66, 0.24, 0.58), Quat::from_rotation_x(wind * 0.12), shell, 70.0, 0.0);
    m.material_box(local(e, 0.0, 0.28 + bob - crouch, 0.16), Vec3::new(0.50, 0.12, 0.42), Quat::IDENTITY, belly, 70.0, 0.0);
    m.cuboid(
        local(e, 0.0, 0.36 + bob - crouch, -0.34),
        Vec3::new(0.40, 0.18, 0.26),
        Quat::IDENTITY,
        hit,
        0.06,
    );
    for i in 0..3 {
        m.material_box(local(e, 0.0, 0.47 + bob - crouch, 0.16 - i as f32 * 0.16), Vec3::new(0.54 - i as f32 * 0.06, 0.055, 0.12), Quat::IDENTITY, if i % 2 == 0 {
                [0.38, 0.39, 0.24]
            } else {
                shell
            }, 70.0, 0.0);
    }
    // Eight splayed legs with a two-joint walk cycle driven by distance.
    for side in [-1.0_f32, 1.0] {
        for i in 0..4 {
            let ph = i as f32 * 1.55 + side * 0.7;
            let (stride, lift) = super::enemy_presentation::walk(e, 0.13, 0.09, ph, 1.0 - wind);
            let z = 0.26 - i as f32 * 0.17;
            let hip = local(e, side * 0.27, 0.32 + bob - crouch, z);
            let knee = local(e, side * 0.50, 0.30 + lift + bob - crouch, z + stride);
            let foot = local(e, side * (0.63 + wind * 0.10), 0.04 + lift, z + stride);
            limb(m, hip, knee, foot, 0.035, [0.27, 0.23, 0.14]);
        }
    }
    for x in [-0.13, 0.13] {
        m.orb(
            local(e, x, 0.40 + bob, -0.47),
            0.045,
            [0.55, 1.0, 0.38],
            2.0,
        );
        let a = time * 3.1 + x * 10.0;
        m.material_beam(local(e, x, 0.42 + bob, -0.46), local(e, x * 2.2 + a.sin() * 0.05, 0.53 + a.cos() * 0.04, -0.74), 0.016, [0.36, 0.38, 0.22], 70.0);
    }
    for x in [-0.08, 0.08] {
        m.material_box(local(e, x, 0.26 + bob, -0.58 - wind * 0.05), Vec3::new(0.045, 0.055, 0.12 + wind * 0.08), Quat::from_rotation_z(x.signum() * (0.25 + wind * 0.35)), [0.45, 0.33, 0.16], 70.0, 0.0);
    }
}

fn sentinel(e: &Enemy, m: &mut Model, time: f32, wind: f32, hit: [f32; 3]) {
    let sway = (time * 0.9 + e.slot as f32).sin() * 0.035;
    let pulse = 0.5 + 0.5 * (time * 2.2).sin();
    let stem = [0.30, 0.28, 0.18];
    let cap = [0.34, 0.48, 0.22];
    let gill = [0.52, 0.40, 0.24];
    for i in 0..5 {
        let a = i as f32 * std::f32::consts::TAU / 5.0 + 0.4;
        m.material_beam(local(e, 0.0, 0.18, 0.0), local(e, a.cos() * 0.34, 0.02, a.sin() * 0.30), 0.045, [0.20, 0.16, 0.11], 70.0);
    }
    for i in 0..4 {
        let y = 0.18 + i as f32 * 0.24;
        m.material_box(local(e, sway * i as f32 * 0.4, y, 0.0), Vec3::new(0.20 - i as f32 * 0.02, 0.26, 0.20 - i as f32 * 0.02), Quat::from_rotation_z(sway * 0.5), if i % 2 == 0 { stem } else { hit }, 70.0, 0.0);
    }
    m.cuboid(
        local(e, sway, 1.19, 0.0),
        Vec3::new(0.92, 0.20, 0.86),
        Quat::from_rotation_z(sway * 0.4),
        cap,
        0.16,
    );
    m.cuboid(
        local(e, sway, 1.30, 0.0),
        Vec3::new(0.64, 0.12, 0.60),
        Quat::from_rotation_z(sway * 0.4),
        [0.42, 0.55, 0.26],
        0.12,
    );
    for i in 0..6 {
        let a = i as f32 * std::f32::consts::TAU / 6.0;
        m.material_box(local(e, sway + a.cos() * 0.40, 1.09, a.sin() * 0.37), Vec3::new(0.16, 0.045, 0.10), Quat::from_rotation_y(a), gill, 70.0, 0.0);
    }
    let swell = 1.0 + pulse * 0.08 + wind * 0.30;
    for (i, (x, z)) in [(-0.26_f32, 0.18_f32), (0.27, 0.20), (0.0, -0.30)]
        .into_iter()
        .enumerate()
    {
        let y = 0.78 + i as f32 * 0.10 + (time * 1.7 + i as f32).sin() * 0.025;
        m.glow_orb(
            local(e, sway + x, y, z),
            0.105 * swell,
            [0.58, 0.90, 0.33],
            1.8 + wind * 2.2,
            0.50 + pulse * 0.14,
        );
    }
    m.orb(local(e, sway, 1.02, -0.19), 0.075, [0.74, 1.0, 0.42], 2.0);
    for i in 0..4 {
        let a = time * 1.3 + i as f32 * 1.7;
        m.glow_voxel(
            local(
                e,
                sway + a.cos() * 0.54,
                1.26 + (a * 1.4).sin() * 0.08,
                a.sin() * 0.5,
            ),
            Vec3::splat(0.020),
            Quat::IDENTITY,
            [0.62, 0.94, 0.36],
            1.4,
            0.8,
        );
    }
}

fn moth(e: &Enemy, m: &mut Model, time: f32, wind: f32, hit: [f32; 3]) {
    let c = e.center();
    let hover = (time * 2.6 + e.slot as f32).sin() * 0.06;
    let body = [0.42, 0.34, 0.48];
    let wing = [0.54, 0.66, 0.36];
    let wing_dark = [0.30, 0.40, 0.24];
    m.material_box(c + Vec3::new(0.0, hover, 0.0), Vec3::new(0.22, 0.18, 0.36), Quat::IDENTITY, body, 72.0, 0.0);
    for i in 0..3 {
        m.material_box(c + Vec3::new(0.0, hover - 0.015 * i as f32, 0.23 + i as f32 * 0.12), Vec3::new(0.16 - i as f32 * 0.025, 0.13, 0.12), Quat::IDENTITY, [0.34, 0.26, 0.40], 72.0, 0.0);
    }
    m.material_box(c + Vec3::new(0.0, hover + 0.03, -0.25), Vec3::new(0.17, 0.15, 0.15), Quat::IDENTITY, [0.50, 0.42, 0.54], 72.0, 0.0);
    for x in [-0.07, 0.07] {
        m.orb(
            c + Vec3::new(x, hover + 0.06, -0.33),
            0.035,
            [0.84, 1.0, 0.52],
            2.4,
        );
        m.beam(
            c + Vec3::new(x, hover + 0.10, -0.33),
            c + Vec3::new(x * 2.5, hover + 0.26, -0.50),
            0.010,
            [0.72, 0.82, 0.52],
            0.4,
        );
    }
    // Four wings. The tell folds them back before the dive; otherwise they beat.
    // Blended travel phase keeps the beat on the drawn body's timeline.
    let beat = (time * 13.0 + super::enemy_presentation::gait_phase(e) * 2.0).sin();
    for side in [-1.0_f32, 1.0] {
        for layer in 0..2 {
            let fold = 1.0 - wind * 0.85;
            let spread = (if layer == 0 { 0.58 } else { 0.44 }) * fold;
            let flap = beat * (0.20 + layer as f32 * 0.06) * (1.0 - wind * 0.7);
            let center = c + Vec3::new(
                side * (0.13 + spread * 0.55),
                hover + 0.03 + layer as f32 * 0.04,
                0.03 - layer as f32 * 0.13,
            );
            let rot = Quat::from_rotation_z(side * (0.22 + flap))
                * Quat::from_rotation_y(side * 0.20 * fold);
            m.cuboid(
                center,
                Vec3::new(spread, 0.022, 0.46 - layer as f32 * 0.12),
                rot,
                if layer == 0 { wing } else { wing_dark },
                0.16,
            );
            m.orb(
                center + Vec3::new(side * spread * 0.30, 0.02, -0.08),
                0.035,
                hit,
                1.4,
            );
        }
    }
    for x in [-0.06, 0.06] {
        m.material_beam(c + Vec3::new(x, -0.08, -0.06), c + Vec3::new(x * 2.2, -0.18, 0.06), 0.012, [0.28, 0.24, 0.20], 72.0);
    }
}

fn warden(e: &Enemy, m: &mut Model, time: f32, wind: f32, hit: [f32; 3]) {
    super::enemy_presentation::warden(e, m, time, wind, hit);
}

// ---- Deep-encounter families -------------------------------------------------

fn mimic(e: &Enemy, m: &mut Model, time: f32, wind: f32, hit: [f32; 3]) {
    let open = if e.alert > 0.0 {
        (1.0 - e.alert / 4.0).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let jaw = (open * 0.75 + wind * 0.35).clamp(0.0, 1.0);
    let wood = [0.30, 0.20, 0.12];
    let trim = [0.55, 0.42, 0.19];
    let dark = [0.10, 0.07, 0.05];
    let tongue = [0.62, 0.16, 0.16];
    m.material_box(local(e, 0.0, 0.34, 0.0), Vec3::new(0.80, 0.42, 0.58), Quat::IDENTITY, wood, 70.0, 0.0);
    for x in [-0.30, 0.30] {
        for z in [-0.19, 0.19] {
            m.material_box(local(e, x, 0.15, z), Vec3::new(0.13, 0.20, 0.14), Quat::IDENTITY, dark, 70.0, 0.0);
        }
    }
    m.material_box(local(e, 0.0, 0.58 + jaw * 0.18, 0.10 - jaw * 0.22), Vec3::new(0.84, 0.12, 0.62), Quat::from_rotation_x(-jaw * 1.05), if jaw > 0.08 { hit } else { wood }, 70.0, 0.0);
    m.material_box(local(e, 0.0, 0.62 + jaw * 0.18, 0.10 - jaw * 0.22), Vec3::new(0.68, 0.035, 0.08), Quat::from_rotation_x(-jaw * 1.05), trim, 70.0, 0.0);
    for x in [-0.36, 0.36] {
        m.material_box(local(e, x, 0.35, 0.0), Vec3::new(0.045, 0.40, 0.60), Quat::IDENTITY, trim, 70.0, 0.0);
    }
    m.material_box(local(e, 0.0, 0.36, -0.31), Vec3::new(0.13, 0.13, 0.06), Quat::IDENTITY, trim, 70.0, 0.0);
    if jaw > 0.10 {
        for i in 0..5 {
            let x = -0.28 + i as f32 * 0.14;
            m.material_box(local(e, x, 0.46, -0.25), Vec3::new(0.05, 0.08 + jaw * 0.04, 0.05), Quat::IDENTITY, [0.86, 0.83, 0.68], 70.0, 0.0);
        }
        let wiggle = (time * 9.0).sin() * 0.04;
        m.beam(
            local(e, 0.0, 0.43, -0.20),
            local(e, wiggle, 0.34, -0.72),
            0.045,
            tongue,
            0.25,
        );
        for x in [-0.12, 0.12] {
            m.orb(local(e, x, 0.50, -0.30), 0.035, [1.0, 0.62, 0.18], 2.2);
        }
    }
}

fn lamprey(e: &Enemy, m: &mut Model, time: f32, wind: f32) {
    let body = [0.20, 0.32, 0.34];
    let dark = [0.10, 0.17, 0.20];
    let coil = wind * 0.22;
    // Travel wave follows the blended drawn phase so it stays fixed in the world between steps.
    let phase = super::enemy_presentation::gait_phase(e);
    for i in 0..7 {
        let t = i as f32 / 6.0;
        let z = -0.24 + t * 1.05;
        let wave = (time * 3.1 + phase * 5.0 - t * 2.6).sin() * (0.06 + t * 0.16);
        let y = 0.25 + (1.0 - t) * 0.08 + (time * 1.8 + t * 2.2).cos() * 0.035;
        m.material_box(local(e, wave, y + coil * t * 0.25, z), Vec3::new(0.15 - t * 0.07, 0.15 - t * 0.06, 0.18), Quat::from_rotation_y(wave * 1.4), if i % 2 == 0 { body } else { dark }, 70.0, 0.0);
        for side in [-1.0_f32, 1.0] {
            m.material_box(local(e, wave + side * (0.10 - t * 0.04), y + 0.03, z + 0.02), Vec3::new(0.07 - t * 0.03, 0.025, 0.12), Quat::from_rotation_z(side * 0.35), [0.28, 0.52, 0.52], 70.0, 0.0);
        }
        if i % 2 == 0 {
            m.glow_voxel(
                local(e, wave + 0.09 - t * 0.03, y + 0.01, z),
                Vec3::splat(0.014),
                Quat::IDENTITY,
                [0.42, 0.94, 1.0],
                1.5,
                0.8,
            );
        }
    }
    let head_wave = (time * 3.1 + phase * 5.0).sin() * 0.07;
    m.material_box(local(e, head_wave, 0.30, -0.36), Vec3::new(0.22, 0.20, 0.22), Quat::IDENTITY, body, 70.0, 0.0);
    m.orb(
        local(e, head_wave, 0.31, -0.48),
        0.10,
        [1.0, 0.34, 0.28],
        2.4,
    );
    m.orb(
        local(e, head_wave, 0.31, -0.49),
        0.055,
        [0.08, 0.02, 0.03],
        0.4,
    );
    for side in [-1.0_f32, 1.0] {
        m.material_beam(local(e, head_wave + side * 0.12, 0.34, -0.38), local(e, head_wave + side * 0.24, 0.30, -0.62 + wind * 0.08), 0.018, [0.42, 0.66, 0.66], 70.0);
    }
}

fn kiln(e: &Enemy, m: &mut Model, time: f32, wind: f32, hit: [f32; 3]) {
    let iron = [0.30, 0.25, 0.20];
    let soot = [0.12, 0.10, 0.09];
    let brass = [0.58, 0.41, 0.16];
    let heat = 0.55 + 0.45 * (time * 3.2).sin().abs();
    let vent = wind.clamp(0.0, 1.0);
    m.material_box(local(e, 0.0, 0.56, 0.0), Vec3::new(0.72, 0.58, 0.72), Quat::IDENTITY, iron, 59.0, 0.0);
    m.material_box(local(e, 0.0, 0.38, -0.34), Vec3::new(0.54, 0.30, 0.18), Quat::IDENTITY, soot, 59.0, 0.0);
    m.cuboid(
        local(e, 0.0, 0.28, -0.45),
        Vec3::new(0.26, 0.10 + vent * 0.22, 0.025),
        Quat::from_rotation_x(-vent * 0.35),
        [0.94, 0.36, 0.08],
        2.0 + heat * 2.0 + vent * 2.5,
    );
    m.material_box(local(e, 0.20, 1.02, 0.12), Vec3::new(0.18, 0.52, 0.18), Quat::IDENTITY, soot, 59.0, 0.0);
    m.material_box(local(e, 0.20, 1.30, 0.12), Vec3::new(0.26, 0.08, 0.26), Quat::IDENTITY, brass, 59.0, 0.0);
    for i in 0..4 {
        let t = (time * 2.0 + i as f32 * 0.25).fract();
        m.glow_voxel(
            local(
                e,
                0.20 + (i as f32 * 1.7).sin() * 0.12,
                1.36 + t * 0.28,
                0.12 + (i as f32 * 2.3).cos() * 0.10,
            ),
            Vec3::splat(0.018 + vent * 0.008),
            Quat::IDENTITY,
            [0.96, 0.42, 0.10],
            1.6 * (1.0 - t),
            0.68,
        );
    }
    for side in [-1.0_f32, 1.0] {
        for i in 0..3 {
            let z = -0.22 + i as f32 * 0.22;
            let (swing, lift) = super::enemy_presentation::walk(
                e, 0.12, 0.075, i as f32 * 2.1 + side, 1.0 - wind);
            limb(
                m,
                local(e, side * 0.30, 0.34, z),
                local(e, side * 0.52, 0.18, z + swing),
                local(e, side * 0.58, 0.04 + lift, z + swing),
                0.045,
                soot,
            );
        }
        m.material_box(local(e, side * 0.42, 0.68, -0.22), Vec3::new(0.10, 0.10, 0.34 + vent * 0.12), Quat::from_rotation_x(vent * 0.30), brass, 59.0, 0.0);
    }
    m.orb(
        local(e, -0.24, 0.80, -0.30),
        0.055,
        [1.0, 0.58, 0.18],
        1.8 + heat,
    );
    m.orb(local(e, 0.24, 0.80, -0.30), 0.055, hit, 1.6);
}

fn porter(e: &Enemy, m: &mut Model, time: f32, wind: f32, hit: [f32; 3]) {
    let frame = [0.34, 0.29, 0.23];
    let brass = [0.56, 0.43, 0.20];
    let cloth = [0.16, 0.24, 0.24];
    let cargo = [0.34, 0.24, 0.14];
    for (x, phase) in [(-0.25, 0.0), (0.25, std::f32::consts::PI)] {
        let (swing, lift) = super::enemy_presentation::walk(
            e, 0.34, 0.12, phase, 1.0 - wind);
        limb(
            m,
            local(e, x, 0.62, 0.0),
            local(e, x * 1.2, 0.32, swing * 0.6),
            local(e, x * 1.25, 0.04 + lift, swing),
            0.085,
            [0.20, 0.17, 0.14],
        );
    }
    m.material_box(local(e, 0.0, 1.02 - wind * 0.05, 0.10), Vec3::new(0.62, 0.64, 0.44), Quat::from_rotation_x(0.18 + wind * 0.12), frame, 59.0, 0.0);
    m.material_box(local(e, 0.0, 1.25, -0.08), Vec3::new(0.52, 0.18, 0.30), Quat::IDENTITY, brass, 59.0, 0.0);
    m.material_box(local(e, 0.0, 0.76, -0.18), Vec3::new(0.12, 0.50, 0.12), Quat::IDENTITY, cloth, 59.0, 0.0);
    m.material_box(local(e, 0.0, 1.34, -0.30), Vec3::new(0.28, 0.24, 0.26), Quat::from_rotation_x(-0.22), [0.38, 0.31, 0.24], 59.0, 0.0);
    m.orb(local(e, 0.0, 1.36, -0.45), 0.040, hit, 1.8);
    for side in [-1.0_f32, 1.0] {
        let hand = local(e, side * 0.52, 0.72 + wind * 0.32, -0.28 - wind * 0.22);
        m.material_beam(local(e, side * 0.30, 1.18, 0.02), hand, 0.070, frame, 59.0);
        m.material_box(hand, Vec3::new(0.15, 0.14, 0.15), Quat::IDENTITY, brass, 59.0, 0.0);
        if side < 0.0 {
            let cargo_bob = (time * 1.4).sin() * 0.015;
            m.material_box(hand + Vec3::new(0.0, 0.24 + cargo_bob, 0.0), Vec3::new(0.40, 0.34, 0.32), Quat::from_rotation_y((time * 0.5).sin() * 0.06), cargo, 59.0, 0.0);
            m.material_box(hand + Vec3::new(0.0, 0.41 + cargo_bob, 0.0), Vec3::new(0.42, 0.05, 0.34), Quat::IDENTITY, brass, 59.0, 0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::IVec3;

    #[test]
    fn proven_families_have_shared_definitions() {
        for kind in [0, 1, 4, 5, 10, 11, 12, 13] {
            let s = species(kind).expect("family must exist");
            assert!(s.health > 0.0 && s.body_height > 0.0 && s.body_width > 0.0);
            assert!(!s.name.is_empty());
        }
        assert_eq!(species(0).unwrap().role, Role::Skirmisher);
        assert_eq!(species(1).unwrap().role, Role::Rooted);
        assert!(species(4).unwrap().flying);
        assert!(!species(5).unwrap().flying);
        assert!(!species(5).unwrap().brawler);
        assert_eq!(species(10).unwrap().name, "Threshold Mimic");
        assert_eq!(species(11).unwrap().name, "Cistern Lamprey");
        assert_eq!(species(12).unwrap().name, "Kiln Crawler");
        assert_eq!(species(13).unwrap().name, "Vault Porter");
        assert!(
            species(3).is_none(),
            "unproven families use the old fallback"
        );
    }

    #[test]
    fn warden_guard_is_breakable_without_save_state() {
        let mut enemy = Enemy::new(IVec3::ZERO, 0, 5, Vec3::ZERO, 0);
        assert!(enemy.guard);
        enemy.health = enemy.max_health() * 0.49;
        assert!(enemy.check_guard_break());
        assert!(!enemy.guard);
        assert!(!enemy.check_guard_break());
    }
}

#[cfg(test)]
mod species_table {
    use super::*;

    /// Comments and equivalent RON spelling do not alter ordered authored rows.
    fn assert_round_trip(rows: &[(u32, Species)], file: &'static str) {
        let authored: Vec<(u32, Species)> = ron::from_str(file).expect("authored species parse");
        let problems: Vec<_> = authored.iter().flat_map(|(kind, row)| row_problems(*kind, row)).collect();
        assert!(problems.is_empty(), "{}", problems.join("\n"));
        assert_eq!(rows, authored.as_slice(), "loaded rows preserve every authored field and ID");
        // Species borrows static authored strings. Retain one serialized fixture
        // for this test process, even if the helper is called again.
        static SERIALIZED: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
        let text = *SERIALIZED.get_or_init(|| {
            Box::leak(ron::ser::to_string_pretty(rows, ron::ser::PrettyConfig::new())
                .unwrap().into_boxed_str())
        });
        let decoded: Vec<(u32, Species)> = ron::from_str(text).expect("serialized species parse");
        assert_eq!(decoded, authored, "roundtrip preserves row order, identity and all fields");
    }

    #[test]
    fn bestiary_ron_round_trips() {
        assert_round_trip(&*SPECIES, SPECIES_RON);
    }

    /// Rewrites assets/bestiary.ron from the loaded table (keeps the header).
    #[test]
    #[ignore = "writes assets/bestiary.ron"]
    fn dump_bestiary_ron() {
        let header = SPECIES_RON.split("[").next().unwrap_or("");
        let text = ron::ser::to_string_pretty(&*SPECIES, ron::ser::PrettyConfig::new()).unwrap();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/bestiary.ron");
        std::fs::write(path, format!("{header}{text}")).unwrap();
    }
}

#[cfg(test)]
#[path = "bestiary_contract_tests.rs"]
mod contract_tests;
