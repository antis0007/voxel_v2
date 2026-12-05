//! `assets/reactions.ron`: what happens when materials meet, as data. Rows are validated and compiled
//! into `engine_core::reaction::ReactionTable`; phase changes and burning come from the material table and
//! need no row. Errors cite `assets/reactions.ron:LINE`.
use crate::BlockId;
use crate::sim_traits::SIM_DIRECT;
use engine_core::material::{MaterialId, SIM_MATERIAL_ROWS, SimMaterial};
use engine_core::reaction::{Reaction, ReactionError, ReactionTable};
use serde::{Deserialize, Serialize};

const FILE: &str = "assets/reactions.ron";
pub(crate) const REACTIONS_RON: &str = include_str!("../../../assets/reactions.ron");

/// One side of a reaction.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Reactant {
    /// One material; `Air` is empty space.
    Block(BlockId),
    /// Every material with an ignition point and something it burns into. Allowed as `a` only.
    Burnable,
    /// Every material (below `SIM_DIRECT`) listing this name in `reaction_tags` in materials.ron.
    /// Expands after explicit rows, so a `Block` row for the same pair wins.
    Tag(TagName),
}

/// A reaction tag name, leaked once at load so `Reactant` stays `Copy`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct TagName(pub &'static str);

impl<'de> Deserialize<'de> for TagName {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        <String as Deserialize>::deserialize(d).map(|s| TagName(&*Box::leak(s.into_boxed_str())))
    }
}

/// A temperature bound on `a`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Threshold {
    /// Kelvin.
    K(f32),
    /// The material's own ignition point.
    Ignition,
}

/// Declarative place condition over sampled fields (fluid level, light level, kelvin).
/// Each bound is inclusive; a missing bound is open. Used for room rules instead of coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldCondition {
    #[serde(default)]
    pub fluid_min: Option<u8>,
    #[serde(default)]
    pub fluid_max: Option<u8>,
    #[serde(default)]
    pub light_min: Option<u8>,
    #[serde(default)]
    pub light_max: Option<u8>,
    /// Kelvin.
    #[serde(default)]
    pub kelvin_min: Option<f32>,
    #[serde(default)]
    pub kelvin_max: Option<f32>,
}

impl FieldCondition {
    /// True when every sampled value lies inside its authored band.
    pub fn holds(&self, fluid: u8, light: u8, kelvin: f32) -> bool {
        self.fluid_min.is_none_or(|v| fluid >= v)
            && self.fluid_max.is_none_or(|v| fluid <= v)
            && self.light_min.is_none_or(|v| light >= v)
            && self.light_max.is_none_or(|v| light <= v)
            && self.kelvin_min.is_none_or(|v| kelvin >= v)
            && self.kelvin_max.is_none_or(|v| kelvin <= v)
    }
}

/// One authored reaction. On a heat tick, when `a`'s temperature is inside the bounds, it fires with
/// chance `rate`: `a` becomes `a_into` and `b` (its neighbour, if any) becomes `b_into`. A missing product
/// keeps the material; a missing temperature keeps the cell's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReactionRow {
    /// What the row is for, in a sentence.
    pub why: String,
    /// Exact cell-volume ratio for a connected-region reaction. These rows are
    /// applied by the sparse world solver, never flattened to a 1:1 GPU pair.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_counts: Option<(u8, u8)>,
    pub a: Reactant,
    #[serde(default)]
    pub b: Option<Reactant>,
    #[serde(default)]
    pub a_above: Option<Threshold>,
    #[serde(default)]
    pub a_below: Option<Threshold>,
    /// Chance per heat tick, in (0, 1].
    pub rate: f64,
    #[serde(default)]
    pub a_into: Option<BlockId>,
    #[serde(default)]
    pub b_into: Option<BlockId>,
    /// Kelvin.
    #[serde(default)]
    pub a_temp: Option<f32>,
    #[serde(default)]
    pub b_temp: Option<f32>,
}

const SECRETS_RON: &str = include_str!("../../../assets/secret_reactions.ron");

/// One authored slot of the per-world secret reaction pool.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretSlot {
    pub id: String,
    pub why: String,
    pub a_choices: Vec<Reactant>,
    pub b_choices: Vec<Reactant>,
    pub products: Vec<(BlockId, Option<BlockId>)>,
    #[serde(default)]
    pub a_above: Option<Threshold>,
    pub rate: f64,
    pub hint_item: String,
}

/// The secret reaction pool file.
#[derive(Clone, Debug, Deserialize)]
pub struct SecretPool {
    pub slots: Vec<SecretSlot>,
}

fn mix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Seeded picks per slot: (slot index, a index, b index, product index). Empty on a bad pool.
pub fn roll_secrets(seed: u64) -> Vec<(usize, usize, usize, usize)> {
    let Ok(pool) = ron::from_str::<SecretPool>(SECRETS_RON) else { return Vec::new() };
    let mut out = Vec::new();
    for (i, s) in pool.slots.iter().enumerate() {
        if s.a_choices.is_empty() || s.b_choices.is_empty() || s.products.is_empty() {
            continue;
        }
        let h = mix(seed ^ mix(i as u64 + 1));
        let pick = |salt: u64, n: usize| (mix(h ^ salt) % n as u64) as usize;
        out.push((i, pick(1, s.a_choices.len()), pick(2, s.b_choices.len()), pick(3, s.products.len())));
    }
    out
}

/// Extra reaction rows for a seed.
pub fn secret_rows(seed: u64) -> Vec<ReactionRow> {
    let Ok(pool) = ron::from_str::<SecretPool>(SECRETS_RON) else { return Vec::new() };
    roll_secrets(seed)
        .into_iter()
        .filter_map(|(i, a, b, p)| {
            let s = pool.slots.get(i)?;
            let (a_into, b_into) = *s.products.get(p)?;
            Some(ReactionRow {
                why: s.why.clone(),
                batch_counts: None,
                a: *s.a_choices.get(a)?,
                b: Some(*s.b_choices.get(b)?),
                a_above: s.a_above,
                a_below: None,
                rate: s.rate,
                a_into: Some(a_into),
                b_into,
                a_temp: None,
                b_temp: None,
            })
        })
        .collect()
}

/// Hint text of each secret slot for a seed (authored copy only).
pub fn hint_text(seed: u64) -> Vec<String> {
    let Ok(pool) = ron::from_str::<SecretPool>(SECRETS_RON) else { return Vec::new() };
    roll_secrets(seed).into_iter().filter_map(|(i, ..)| pool.slots.get(i).map(|s| s.hint_item.clone())).collect()
}

/// Base rows, plus the seeded secret rows when `secrets_on` (default off).
pub fn reaction_rows_for(seed: u64, secrets_on: bool) -> Vec<ReactionRow> {
    let mut rows: Vec<ReactionRow> = ron::from_str(REACTIONS_RON).unwrap_or_default();
    if secrets_on {
        rows.extend(secret_rows(seed));
    }
    rows
}

/// 1-based line where row `index` starts: the pretty printer opens each row on a line of its own.
fn line_of_row(text: &str, index: usize) -> usize {
    text.lines().enumerate().filter(|(_, l)| l.trim_end() == "    (").nth(index).map_or(1, |(i, _)| i + 1)
}

/// Kelvin to 0.1 K, in f64 so an authored 383.15 lands on 3832 without depending on f32 spacing.
fn deci_kelvin(kelvin: f32) -> Option<u16> {
    let k = kelvin as f64;
    (k > 0.0 && k <= 6553.5).then(|| (k * 10.0).round() as u16)
}

/// The one-byte sim row of a block (`crate::sim_traits::sim_row`).
fn m(block: BlockId) -> u8 {
    MaterialId::from(block).0
}

fn id(block: Option<BlockId>) -> MaterialId {
    block.map_or(MaterialId::NONE, MaterialId::from)
}

/// The materials a reactant stands for.
fn expand(reactant: Reactant, table: &[SimMaterial; SIM_MATERIAL_ROWS]) -> Vec<u8> {
    match reactant {
        Reactant::Block(b) => vec![m(b)],
        Reactant::Burnable => (0..crate::ALL_BLOCK_IDS.len().min(SIM_DIRECT) as u8)
            .filter(|&m| table[m as usize].ignite != 0 && table[m as usize].burns_into != MaterialId::NONE)
            .collect(),
        Reactant::Tag(tag) => (0..crate::ALL_BLOCK_IDS.len().min(SIM_DIRECT) as u8)
            .filter(|&m| crate::MATERIAL_TABLE[m as usize].reaction_tags.contains(&tag.0))
            .collect(),
    }
}

/// Material ids (below `SIM_DIRECT`) listing `tag` in `reaction_tags`; what `Reactant::Tag` expands to.
pub fn tagged_materials(tag: &str) -> Vec<u8> {
    (0..crate::ALL_BLOCK_IDS.len().min(SIM_DIRECT) as u8)
        .filter(|&m| crate::MATERIAL_TABLE[m as usize].reaction_tags.contains(&tag))
        .collect()
}

/// (valid, total rows, rows using a Tag reactant) of the shipped `assets/reactions.ron`.
pub fn shipped_row_counts() -> (bool, usize, usize) {
    match parse(REACTIONS_RON) {
        Ok(rows) => (true, rows.len(), rows.iter().filter(|r| has_tag(r)).count()),
        Err(_) => (false, 0, 0),
    }
}

fn has_tag(r: &ReactionRow) -> bool {
    [Some(r.a), r.b].into_iter().flatten().any(|x| matches!(x, Reactant::Tag(_)))
}

/// Parse and validate drafts against the runtime material table. This also compiles
/// ordinary reactions, so drafts receive the same pair/capacity checks as the game.
pub fn parse(text: &str) -> Result<Vec<ReactionRow>, Vec<String>> {
    let rows: Vec<ReactionRow> = ron::from_str(text).map_err(|error| vec![format!("{FILE}:{error}")])?;
    compile(&rows, text, &crate::SIM_TABLE)?;
    Ok(rows)
}

/// Validate and compile every row; all problems are reported, each with its line.
pub(crate) fn compile(rows: &[ReactionRow], text: &str, table: &[SimMaterial; SIM_MATERIAL_ROWS]) -> Result<ReactionTable, Vec<String>> {
    let mut out = ReactionTable::default();
    let mut errors = Vec::new();
    let mut batch_pairs = std::collections::HashSet::new();
    let mut batch_products = std::collections::HashSet::new();
    // Explicit rows first, tag rows after, so explicit rows keep priority.
    let order = (0..rows.len()).filter(|&i| !has_tag(&rows[i])).chain((0..rows.len()).filter(|&i| has_tag(&rows[i])));
    for index in order {
        let r = &rows[index];
        let tagged = has_tag(r);
        let line = line_of_row(text, index);
        let mut fail = |message: String| errors.push(format!("{FILE}:{line}: {message}"));
        if !(r.rate > 0.0 && r.rate <= 1.0) {
            fail(format!("rate must be in (0, 1], not {}", r.rate));
        }
        if r.b.is_none() && (r.b_into.is_some() || r.b_temp.is_some()) {
            fail("a single-cell row has no b_into or b_temp".into());
        }
        for x in [Some(r.a), r.b].into_iter().flatten() {
            if let Reactant::Tag(tag) = x
                && expand(x, table).is_empty()
            {
                fail(format!("no material has reaction tag {:?}", tag.0));
            }
        }
        if r.b == Some(Reactant::Burnable) {
            fail("Burnable is only allowed as a".into());
        }
        let shared = |b: BlockId| (b as usize) >= SIM_DIRECT;
        if [Some(r.a), r.b].into_iter().flatten().any(|x| matches!(x, Reactant::Block(b) if shared(b)))
            || [r.a_into, r.b_into].into_iter().flatten().any(shared)
        {
            fail(format!("reactions name only blocks with their own sim row (ids below {SIM_DIRECT})"));
        }
        if r.rate > 0.0 && Reaction::rate_from(r.rate) == 0 {
            fail(format!("rate {} rounds to a chance of zero per heat tick", r.rate));
        }
        if r.a_into.is_none() && r.b_into.is_none() {
            fail("the row changes no material, so its condition would never clear".into());
        }
        if let (Reactant::Block(a), Some(Reactant::Block(b))) = (r.a, r.b)
            && a == b
        {
            fail(format!("a self-pair ({a:?} + {a:?}) has no first cell to hold the condition"));
        }
        if r.b.is_none() && matches!(r.a, Reactant::Block(a) if table[usize::from(m(a))].class == engine_core::material::MovementClass::Void) {
            fail("empty space does nothing on its own; give it a partner".into());
        }
        if let Some((a_count, b_count)) = r.batch_counts {
            if a_count == 0 || b_count == 0 || u16::from(a_count) + u16::from(b_count) > 16 {
                fail("batch counts must be positive and total at most 16 cells".into());
            }
            if !matches!((r.a, r.b), (Reactant::Block(_), Some(Reactant::Block(_))))
                || r.a_into.is_none() || r.a_into != r.b_into || r.rate != 1.0
                || r.a_temp.is_some() || r.b_temp.is_some()
                || matches!(r.a_above, Some(Threshold::Ignition))
                || matches!(r.a_below, Some(Threshold::Ignition)) {
                fail("batch reactions require two explicit materials, one shared product, rate 1 and numeric bounds".into());
            }
            for bound in [r.a_above, r.a_below].into_iter().flatten() {
                if let Threshold::K(k) = bound { if deci_kelvin(k).is_none() { fail("invalid batch temperature".into()); } }
            }
            if let (Some(Threshold::K(lo)), Some(Threshold::K(hi))) = (r.a_above, r.a_below) {
                if lo > hi { fail("batch lower bound exceeds upper bound".into()); }
            }
            if let (Reactant::Block(a), Some(Reactant::Block(b))) = (r.a, r.b) {
                let pair = (m(a).min(m(b)), m(a).max(m(b)));
                if !batch_pairs.insert(pair) {
                    fail(format!("batch pair {a:?} + {b:?} already has a row"));
                }
            }
            if let Some(product) = r.a_into
                && !batch_products.insert(m(product))
            {
                fail(format!("batch product {product:?} already has a row"));
            }
            continue;
        }
        let temp = |name: &str, kelvin: Option<f32>, fail: &mut dyn FnMut(String)| match kelvin {
            None => 0,
            Some(k) => deci_kelvin(k).unwrap_or_else(|| {
                fail(format!("{name} must be in (0, 6553.5] K, not {k}"));
                0
            }),
        };
        let (a_temp, b_temp) = (temp("a_temp", r.a_temp, &mut fail), temp("b_temp", r.b_temp, &mut fail));
        let rate = Reaction::rate_from(r.rate);
        for a in expand(r.a, table) {
            let bound = |t: Option<Threshold>, open: u16, fail: &mut dyn FnMut(String)| match t {
                None => open,
                Some(Threshold::K(k)) => deci_kelvin(k).unwrap_or_else(|| {
                    fail(format!("a threshold must be in (0, 6553.5] K, not {k}"));
                    open
                }),
                Some(Threshold::Ignition) if table[a as usize].ignite != 0 => table[a as usize].ignite,
                Some(Threshold::Ignition) => {
                    fail(format!("Ignition needs a material with an ignition point; {:?} has none", BlockId::from_u32(a as u32)));
                    open
                }
            };
            let (a_above, a_below) = (bound(r.a_above, 0, &mut fail), bound(r.a_below, u16::MAX, &mut fail));
            if a_above > a_below {
                fail("a_above is above a_below".into());
            }
            let reaction =
                Reaction { rate, a_above, a_below, a_temp, b_temp, a_into: id(r.a_into), b_into: id(r.b_into), ..Reaction::ALWAYS };
            let name = |m: u8| format!("{:?}", BlockId::from_u32(m as u32));
            let added = match r.b {
                None => out.add_unary(MaterialId(a), reaction).map_err(|e| (e, name(a))),
                Some(b) => expand(b, table)
                    .into_iter()
                    .filter(|&b| !(tagged && b == a))
                    .try_for_each(|b| out.add_pair(MaterialId(a), MaterialId(b), reaction).map_err(|e| (e, format!("{} + {}", name(a), name(b))))),
            };
            match added {
                Ok(()) => {}
                Err((ReactionError::Duplicate, _)) if tagged => {}
                Err((ReactionError::Duplicate, who)) => fail(format!("{who} already has a row")),
                Err((ReactionError::Full, _)) => fail("more than 255 compiled rows".into()),
            }
        }
    }
    // A `Burnable` row checks each material it stands for; report each message once.
    let mut seen = std::collections::HashSet::new();
    errors.retain(|e| seen.insert(e.clone()));
    if errors.is_empty() { Ok(out) } else { Err(errors) }
}

#[cfg(test)]
#[path = "reactions_tests.rs"]
mod tests;

/// Authored rows shared by packed pair compilation and sparse region reactions.
pub static ROWS: std::sync::LazyLock<Vec<ReactionRow>> = std::sync::LazyLock::new(|| {
    parse(REACTIONS_RON).unwrap_or_else(|errors| panic!("invalid reactions: {}", errors.join("\n")))
});
