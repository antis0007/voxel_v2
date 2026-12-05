//! `assets/biomes.ron`: one prototype per placed biome family, in the field space the worldgen
//! weights read. Ocean, coast and marsh are rule-placed and have no row.
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

const SOURCE: &str = include_str!("../../../assets/biomes.ron");

/// The side of an axis centre that carries no penalty, for limits like a treeline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Open {
    #[default]
    Neither,
    /// Values above the centre keep full weight.
    Above,
    /// Values below the centre keep full weight.
    Below,
}

/// A tolerance curve on one field: full weight at `centre`, falling off over `width`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Axis {
    pub centre: f32,
    pub width: f32,
    #[serde(default)]
    pub open: Open,
}

/// Rock a family needs under it before it can win a column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Substrate {
    Volcanic,
    Carbonate,
    Anomaly,
}

/// One family prototype. An absent axis does not constrain the family.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FamilyDef {
    /// `Biome` variant name, e.g. `VolcanicField`.
    pub name: String,
    /// Stable snake_case key for data and the naming generator; display text stays on `Biome::label`.
    pub id: String,
    pub temperature: Axis,
    pub moisture: Axis,
    /// Metres.
    #[serde(default)]
    pub elevation: Option<Axis>,
    #[serde(default)]
    pub slope: Option<Axis>,
    /// 0..1, drainage and lake edge.
    #[serde(default)]
    pub wetness: Option<Axis>,
    #[serde(default)]
    pub requires: Option<Substrate>,
    /// Added to the family's log-weight.
    #[serde(default)]
    pub bias: f32,
    /// Sub-biomes picked inside this family per cell; empty keeps the plain family everywhere.
    #[serde(default)]
    pub variants: Vec<VariantDef>,
}

/// A sub-biome of one family. Absent axes do not constrain; `weight` is its share against the
/// plain family, which always weighs 1.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VariantDef {
    /// Stable snake_case key, unique across every family.
    pub id: String,
    pub weight: f32,
    #[serde(default)]
    pub temperature: Option<Axis>,
    #[serde(default)]
    pub moisture: Option<Axis>,
    #[serde(default)]
    pub elevation: Option<Axis>,
    #[serde(default)]
    pub slope: Option<Axis>,
    /// Single-cell ground plants this variant grows on soil, read only from the dormant
    /// generator 697 (`BIOME_VARIANT_FLORA_GENERATOR`). Empty keeps the family flora.
    #[serde(default)]
    pub plants: Vec<crate::BlockId>,
    /// Share of open soil cells that carry one of `plants`, 0..1.
    #[serde(default)]
    pub plant_cover: f32,
    /// Top block replacing the family's soil (grass, dirt, snow grass) from generator 697.
    #[serde(default)]
    pub surface: Option<crate::BlockId>,
    /// Block of the homestead apron in this variant (generator 697 and later); `None` keeps cobblestone.
    #[serde(default)]
    pub structure_palette: Option<crate::BlockId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BiomeTable {
    pub families: Vec<FamilyDef>,
}

/// Biome locator: nearest surveyed cell (by squared distance) whose family or variant id is
/// `target`. Only cells in `known` (cx, cz, biome id) are searched, so undiscovered terrain
/// is never revealed; surveying more cells widens what can be found. Ties break by lower (cx, cz).
pub fn locate_known<'a>(known: impl IntoIterator<Item = (i32, i32, &'a str)>, from: (i32, i32), target: &str) -> Option<(i32, i32)> {
    known.into_iter()
        .filter(|(_, _, id)| *id == target)
        .map(|(x, z, _)| {
            let (dx, dz) = ((x - from.0) as i64, (z - from.1) as i64);
            (dx * dx + dz * dz, x, z)
        })
        .min()
        .map(|(_, x, z)| (x, z))
}

const WRECK_SOURCE: &str = include_str!("../../../assets/wrecks.ron");

/// One wreck cargo hold: stacks are (item, min count, max count).
#[derive(Debug, Clone, Deserialize)]
pub struct WreckCargo {
    pub id: String,
    pub weight: u32,
    pub mass_per_item: f32,
    pub owner: String,
    pub salvage_claim: bool,
    pub stacks: Vec<(String, u32, u32)>,
}

#[derive(Debug, Deserialize)]
struct WreckTable {
    cargo: Vec<WreckCargo>,
}

/// Parsed `assets/wrecks.ron`, loaded once; empty on a parse error.
pub fn wreck_cargo_table() -> &'static [WreckCargo] {
    static TABLE: OnceLock<Vec<WreckCargo>> = OnceLock::new();
    TABLE.get_or_init(|| match ron::from_str::<WreckTable>(WRECK_SOURCE) {
        Ok(t) => t.cargo,
        Err(e) => {
            eprintln!("assets/wrecks.ron: {e}");
            Vec::new()
        }
    })
}

/// Weighted cargo pick from a per-site seeded hash; returns resolved
/// stacks (item, count) and total mass.
pub fn wreck_cargo_for(seed: u64) -> Option<(&'static WreckCargo, Vec<(String, u32)>, f32)> {
    let table = wreck_cargo_table();
    let total: u64 = table.iter().map(|c| c.weight as u64).sum();
    if total == 0 {
        return None;
    }
    let mix = |x: u64| {
        let mut z = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    };
    let mut roll = mix(seed) % total;
    let cargo = table.iter().find(|c| {
        if roll < c.weight as u64 {
            true
        } else {
            roll -= c.weight as u64;
            false
        }
    })?;
    let mut stacks = Vec::new();
    let mut count_total = 0u32;
    for (i, (item, lo, hi)) in cargo.stacks.iter().enumerate() {
        let span = hi.saturating_sub(*lo) as u64 + 1;
        let n = lo + (mix(seed ^ (i as u64 + 1).wrapping_mul(0xA24B_AED4_963E_E407)) % span) as u32;
        count_total += n;
        stacks.push((item.clone(), n));
    }
    let mass = count_total as f32 * cargo.mass_per_item;
    Some((cargo, stacks, mass))
}

/// The parsed `assets/biomes.ron`, loaded once.
pub fn biome_table() -> &'static BiomeTable {
    static TABLE: OnceLock<BiomeTable> = OnceLock::new();
    TABLE.get_or_init(|| {
        let table: BiomeTable = ron::from_str(SOURCE).unwrap_or_else(|e| panic!("assets/biomes.ron: {e}"));
        assert!(!table.families.is_empty(), "assets/biomes.ron: no families");
        let mut ids = std::collections::HashSet::new();
        for family in &table.families {
            assert!(ids.insert(&family.id), "assets/biomes.ron: duplicate family {}", family.id);
            assert!(family.bias.is_finite(), "assets/biomes.ron: invalid bias for {}", family.id);
            for axis in [Some(&family.temperature), Some(&family.moisture), family.elevation.as_ref(), family.slope.as_ref(), family.wetness.as_ref()].into_iter().flatten() {
                assert!(axis.centre.is_finite() && axis.width.is_finite() && axis.width > 0.0,
                    "assets/biomes.ron: invalid axis for {}", family.id);
            }
            for variant in &family.variants {
                assert!(ids.insert(&variant.id), "assets/biomes.ron: duplicate variant {}", variant.id);
                assert!(variant.weight.is_finite() && variant.weight > 0.0,
                    "assets/biomes.ron: invalid weight for {}", variant.id);
                assert!(variant.plant_cover.is_finite() && (0.0..=1.0).contains(&variant.plant_cover),
                    "assets/biomes.ron: invalid plant_cover for {}", variant.id);
                for axis in [variant.temperature.as_ref(), variant.moisture.as_ref(), variant.elevation.as_ref(), variant.slope.as_ref()].into_iter().flatten() {
                    assert!(axis.centre.is_finite() && axis.width.is_finite() && axis.width > 0.0,
                        "assets/biomes.ron: invalid axis for {}", variant.id);
                }
            }
        }
        table
    })
}

