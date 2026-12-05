//! The spell table owns base numbers, names, colour, sound, class and unlocks.
//! Functional copy lives in the shared, validated description catalog.
//!
//! The old per-field `match` functions (`spell_name`, `spell_cost`,
//! `spell_cooldown`, ...) now look rows up here. Adding a spell is one new row,
//! kept sorted by id, plus any new behaviour in the cast and flight code. Tests
//! check that ids are sorted and unique and that every row is complete.
use super::*;
pub mod card;

pub use engine_content::spells::{Class, Palette, Unlock};
pub type SpellDef = engine_content::spells::SpellDef<Cue, &'static str>;

/// Shown for ids that are not in the table.
const UNKNOWN_HINT: &str = "Empty wand slot.";

/// A validated draft table that replaces the compiled one. Only the dev
/// panel's headless Wand Lab sets it, before anything reads `SPELLS`.
pub static SPELLS_OVERRIDE: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// Every spell, sorted by id, loaded from `assets/spells.ron`. Derefs to the
/// live table, which a development reload ([`reload_from`]) may swap whole.
pub static SPELLS: SpellTable = SpellTable;

/// Handle to the live spell table; derefs to a `'static` slice.
pub struct SpellTable;

impl std::ops::Deref for SpellTable {
    type Target = [SpellDef];
    fn deref(&self) -> &[SpellDef] {
        live_table()
    }
}

fn base_text() -> &'static str {
    SPELLS_OVERRIDE.get().copied().unwrap_or(SPELLS_RON)
}

fn build_table(text: &str) -> Result<Vec<SpellDef>, String> {
    let rows = engine_content::spells::parse::<Cue>(text).map_err(|errors| format!("{errors:?}"))?;
    if rows.is_empty() {
        return Err("table has no spells".into());
    }
    Ok(rows.into_iter().map(engine_content::spells::SpellDef::into_runtime).collect())
}

fn store() -> &'static std::sync::RwLock<&'static [SpellDef]> {
    static STORE: std::sync::LazyLock<std::sync::RwLock<&'static [SpellDef]>> =
        std::sync::LazyLock::new(|| std::sync::RwLock::new(base_table()));
    &STORE
}

/// The table built at launch (compiled text or the Wand Lab override).
fn base_table() -> &'static [SpellDef] {
    static BASE: std::sync::LazyLock<&'static [SpellDef]> = std::sync::LazyLock::new(|| {
        let table = build_table(base_text()).unwrap_or_else(|e| panic!("assets/spells.ron: {e}"));
        Box::leak(table.into_boxed_slice())
    });
    *BASE
}

fn live_table() -> &'static [SpellDef] {
    match store().read() {
        Ok(guard) => *guard,
        Err(poisoned) => *poisoned.into_inner(),
    }
}

fn swap_table(table: &'static [SpellDef]) {
    match store().write() {
        Ok(mut guard) => *guard = table,
        Err(poisoned) => *poisoned.into_inner() = table,
    }
}

/// File a spell table reload reads under the asset directory.
pub const RELOAD_FILE: &str = "spells.ron";
/// Most development swaps per launch; bounds the tables leaked by reloads.
pub const RELOAD_CAP: u32 = 64;
static RELOADS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static UNCHANGED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static REVERTS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static LIVE_HASH: std::sync::LazyLock<std::sync::atomic::AtomicU64> =
    std::sync::LazyLock::new(|| std::sync::atomic::AtomicU64::new(text_hash(base_text())));

/// FNV-1a over the source text; only compares reload inputs, never saved.
fn text_hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// Successful development reloads since launch.
pub fn reloads() -> u32 {
    RELOADS.load(std::sync::atomic::Ordering::Relaxed)
}
/// Reloads skipped because the file matched the live table.
pub fn unchanged_reloads() -> u32 {
    UNCHANGED.load(std::sync::atomic::Ordering::Relaxed)
}
/// Reverts to the launch table since launch.
pub fn reverts() -> u32 {
    REVERTS.load(std::sync::atomic::Ordering::Relaxed)
}
/// True while the live table is the one built at launch.
pub fn built_in_live() -> bool {
    LIVE_HASH.load(std::sync::atomic::Ordering::Relaxed) == text_hash(base_text())
}

/// Development reload: parse and check `dir/spells.ron` whole, then swap.
/// Any error keeps the current table. `Ok(false)` = unchanged text, no swap.
pub fn reload_from(dir: &std::path::Path) -> Result<bool, String> {
    let path = dir.join(RELOAD_FILE);
    let size = std::fs::metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?.len();
    if size > 4 * 1024 * 1024 {
        return Err(format!("{}: larger than 4 MiB", path.display()));
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    if text.len() > 4 * 1024 * 1024 {
        return Err(format!("{}: larger than 4 MiB", path.display()));
    }
    let hash = text_hash(&text);
    if hash == LIVE_HASH.load(std::sync::atomic::Ordering::Relaxed) {
        UNCHANGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return Ok(false);
    }
    if reloads() >= RELOAD_CAP {
        return Err(format!("reload limit of {RELOAD_CAP} reached; restart to reload again"));
    }
    let table = build_table(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    swap_table(Box::leak(table.into_boxed_slice()));
    LIVE_HASH.store(hash, std::sync::atomic::Ordering::Relaxed);
    RELOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Ok(true)
}

/// Development revert: put the launch table back. `false` = already live.
pub fn revert_to_built_in() -> bool {
    let hash = text_hash(base_text());
    if hash == LIVE_HASH.load(std::sync::atomic::Ordering::Relaxed) {
        return false;
    }
    swap_table(base_table());
    LIVE_HASH.store(hash, std::sync::atomic::Ordering::Relaxed);
    REVERTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    true
}
const SPELLS_RON: &str = include_str!("../../../../../assets/spells.ron");
#[cfg(test)]
const SPELLS_HEADER: &str = "// The spell table. One entry per spell, sorted by id.
// Edit here, not in Rust. `cargo test spells_ron_round_trips` checks the format.
// color is linear RGB; audio is (cue, gain); class and unlock are enum names from spell_defs.rs.
";

/// The row for a spell id, if it has one.
pub fn def(id: u32) -> Option<&'static SpellDef> {
    let table = live_table();
    table.binary_search_by_key(&id, |d| d.id).ok().and_then(|i| table.get(i))
}

/// Total mana of an ordered focus deck, from the shared bounded compiler.
pub fn deck_cost(deck: &[u32]) -> f32 {
    engine_content::spells::compile_deck(&SPELLS, deck)
        .iter()
        .map(|op| match op {
            engine_content::spells::SpellOp::Spend(c) => *c,
            _ => 0.0,
        })
        .sum()
}

pub fn spell_name(spell: u32) -> &'static str {
    def(spell).map_or("Unknown spell", |d| d.name)
}

pub fn spell_hint(spell: u32) -> &'static str {
    card::description(spell).map_or(UNKNOWN_HINT, |entry| entry.text.as_str())
}

pub fn spell_kind_tag(spell: u32) -> &'static str {
    def(spell).map_or("PROJECTILE", |d| d.tag)
}

pub fn spell_color(spell: u32) -> [f32; 3] {
    def(spell).map_or(PALETTE_AMBER, |d| d.color)
}

pub fn spell_cost(spell: u32) -> f32 {
    // Mend's mana comes from the shared sigil_mend sequence (same 30 as the row).
    if spell == 1 || spell == 4 {
        let id = if spell == 1 { "sigil_mend" } else { "sigil_ward" };
        if let Some(c) = crate::world::factory::chips::sequence::sequence_mana(id) {
            return c;
        }
    }
    def(spell).map_or(12.0, |d| d.cost)
}

pub fn spell_cooldown(spell: u32) -> f32 {
    def(spell).map_or(0.28, |d| d.cooldown)
}

pub fn spell_cast_delay_delta(spell: u32) -> f32 {
    def(spell).map_or(0.0, |d| d.cast_delay)
}

pub fn spell_recharge_delta(spell: u32) -> f32 {
    def(spell).map_or(0.0, |d| d.recharge)
}

pub fn spell_spread_delta(spell: u32) -> f32 {
    def(spell).map_or(0.0, |d| d.spread)
}

/// Stacked burst modifiers for a chain of modifier spells (order-independent).
pub fn stacked_burst(spells: &[u32]) -> engine_content::spells::BurstMod {
    spells
        .iter()
        .filter_map(|s| def(*s).map(|d| d.burst))
        .fold(Default::default(), |a, b| a.stack(b))
}

pub fn spell_base_damage(spell: u32) -> f32 {
    def(spell).map_or(0.0, |d| d.damage)
}

/// Damage a bolt deals on a direct hit. Older spells keep a floor of 22 so a
/// missing table value never makes a bolt toothless; the deliberately weak
/// spam and utility bolts (Chainsaw, Bounce orb, Lodestone, Dig bolt, Scatter
/// shot pellets) are allowed to be below it.
pub fn spell_hit_damage(spell: u32) -> f32 {
    let base = spell_base_damage(spell);
    if matches!(spell, 71 | 76 | 84 | 86 | 87) {
        base
    } else {
        base.max(22.0)
    }
}

pub fn spell_base_speed(spell: u32) -> f32 {
    def(spell).map_or(26.0, |d| d.speed)
}

/// Sound family and pitch for a spell's cast and bounce.
pub fn spell_audio(spell: u32) -> (Cue, f32) {
    def(spell).map_or((Cue::Spark, 1.0), |d| d.audio)
}

pub fn spell_class(spell: u32) -> Class {
    def(spell).map_or(Class::Other, |d| d.class)
}

/// Can a wand of this tier hold the spell, given what rare magic is found?
pub fn spell_available(spell: u32, wand: u32, rare: u32) -> bool {
    if wand == 0 || spell == wands::EMPTY || spell > MAX_SPELL_ID {
        return false;
    }
    let Some(d) = def(spell) else {
        return false;
    };
    match d.unlock {
        Unlock::FirstWand => wand >= 1,
        Unlock::SecondWandOrRare => wand >= 2 || rare != 0,
        Unlock::ThirdWandOrTwoRare => wand >= 3 || rare.count_ones() >= 2,
        Unlock::ThirdWand => wand >= 3,
        Unlock::RareBit => rare.checked_shr(spell).is_some_and(|bits| bits & 1 != 0),
        Unlock::Never => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_sorted_by_id_with_no_duplicates() {
        for pair in SPELLS.windows(2) {
            assert!(
                pair[0].id < pair[1].id,
                "{} ({}) must come before {} ({})",
                pair[0].name,
                pair[0].id,
                pair[1].name,
                pair[1].id
            );
        }
    }

    #[test]
    fn every_row_is_inside_the_id_space_and_complete() {
        for d in SPELLS.iter() {
            assert!(d.id <= MAX_SPELL_ID, "{} is above MAX_SPELL_ID", d.name);
            assert_eq!(def(d.id).map(|row| row.id), Some(d.id), "lookup of {}", d.name);
            assert!(!d.name.is_empty() && !d.tag.is_empty());
            assert!(d.cost.is_finite() && d.cost >= 0.0, "{} cost", d.name);
            assert!(d.cooldown.is_finite() && d.cooldown >= 0.0, "{} cooldown", d.name);
            assert!(d.speed.is_finite() && d.speed > 0.0, "{} speed", d.name);
            assert!(d.damage.is_finite() && d.damage >= 0.0, "{} damage", d.name);
            assert!(d.audio.1 > 0.0 && d.audio.1.is_finite(), "{} pitch", d.name);
            assert!(
                d.color.iter().all(|c| (0.0..=1.0).contains(c)),
                "{} colour",
                d.name
            );
        }
    }

    #[test]
    fn only_the_empty_slot_is_unobtainable() {
        for d in SPELLS.iter() {
            assert_eq!(
                d.unlock == Unlock::Never,
                d.id == wands::EMPTY,
                "{} ({}) unlock {:?}",
                d.name,
                d.id,
                d.unlock
            );
        }
    }

    #[test]
    fn unknown_ids_fall_back_to_the_documented_defaults() {
        for id in (0..=MAX_SPELL_ID + 1).filter(|id| def(*id).is_none()).chain([4000]) {
            assert!(def(id).is_none());
            assert_eq!(spell_name(id), "Unknown spell");
            assert_eq!(spell_class(id), Class::Other);
            assert_eq!(spell_cost(id), 12.0);
            assert_eq!(spell_cooldown(id), 0.28);
            assert_eq!(spell_base_speed(id), 26.0);
            assert!(!spell_available(id, 3, !0));
        }
    }

    #[test]
    fn classes_agree_with_the_wand_predicates() {
        for d in SPELLS.iter() {
            assert_eq!(wands::projectile(d.id), d.class == Class::Projectile, "{}", d.name);
            assert_eq!(wands::is_modifier(d.id), d.class == Class::Modifier, "{}", d.name);
            assert_eq!(wands::is_effect(d.id), d.class == Class::Effect, "{}", d.name);
        }
    }
}

#[cfg(test)]
mod table_file {
    /// Preserve the complete ordered schema, not comments or escape spelling.
    #[test]
    fn spells_ron_round_trips() {
        let authored = engine_content::spells::parse::<super::Cue>(super::SPELLS_RON)
            .expect("authored spells pass strict validation");
        let text = ron::ser::to_string_pretty(&*super::SPELLS, ron::ser::PrettyConfig::new()).unwrap();
        let decoded = engine_content::spells::parse::<super::Cue>(&text)
            .expect("serialized spells pass strict validation");
        assert_eq!(decoded, authored, "runtime serialization preserves ordered IDs and every field");
        let again = ron::ser::to_string_pretty(&decoded, ron::ser::PrettyConfig::new()).unwrap();
        let reparsed = engine_content::spells::parse::<super::Cue>(&again)
            .expect("roundtripped spells pass strict validation");
        assert_eq!(reparsed, authored);
    }

    /// Rewrites assets/spells.ron from the loaded table (keeps the header).
    #[test]
    #[ignore = "writes assets/spells.ron"]
    fn dump_spells_ron() {
        let text = ron::ser::to_string_pretty(&*super::SPELLS, ron::ser::PrettyConfig::new()).unwrap();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/spells.ron");
        std::fs::write(path, format!("{}{text}", super::SPELLS_HEADER)).unwrap();
    }
}
