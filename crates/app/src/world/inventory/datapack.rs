//! Content overrides from `<save dir>/datapack/`, a data-pack equivalent.
//!
//! Reads `recipes.ron` and `equipment_slots.ron`. Recipe tables are built once on first use,
//! so [`install`] must run at startup before anything reads a recipe; a later
//! call is refused with a log line and the built-in table stays.
use super::{RecipeRow, RecipeTableRows};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

pub const DIR: &str = "datapack";
pub const RECIPES_FILE: &str = "recipes.ron";

static PENDING: Mutex<Option<RecipeTableRows>> = Mutex::new(None);
static TAKEN: AtomicBool = AtomicBool::new(false);
static PACK_HASH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Combined hash of the content layers applied by the last [`install`].
pub fn pack_hash() -> u64 {
    PACK_HASH.load(Ordering::Acquire)
}

/// Reads overrides under `save_dir` and logs which loaded or were refused.
pub fn install(save_dir: &Path) {
    {
        let dir = save_dir.join(DIR);
        // Global layer: `datapack_global/` beside the save folder; the world layer overrides it.
        let global = save_dir.parent().map(|p| p.join("datapack_global"));
        let mut layers = vec![];
        if let Some(g) = global.as_deref() {
            layers.push((engine_content::PackLayer::Global, g));
        }
        layers.push((engine_content::PackLayer::World, dir.as_path()));
        let (_, mut set) = engine_content::resolve_table("recipes", "", &layers);
        // The other overridable tables join the hash only when a pack supplies them.
        for id in ["equipment_slots", "armor_values"] {
            let (_, extra) = engine_content::resolve_table(id, "", &layers);
            set.layers
                .extend(extra.layers.into_iter().filter(|(l, _, _)| *l != engine_content::PackLayer::Builtin));
        }
        let hash = set.combined_hash();
        engine_content::log_info!("datapack", "pack hash {:016x}", hash);
        PACK_HASH.store(hash, Ordering::Release);
        // Sidecar record beside the save so a world remembers which packs shaped it.
        let record = save_dir.join("pack_hash.txt");
        let text = format!("{hash:016x}\n");
        let previous = std::fs::read_to_string(&record).ok();
        if let Some(old) = previous.as_deref().filter(|o| *o != text.as_str()) {
            engine_content::log_warn!(
                "datapack",
                "content packs changed since this world was saved (was {}, now {})",
                old.trim(),
                text.trim()
            );
        }
        if previous.as_deref() != Some(text.as_str()) {
            if let Err(e) = std::fs::write(&record, text) {
                engine_content::log_warn!("datapack", "could not record {}: {e}", record.display());
            }
        }
    }
    let slots = save_dir.join(DIR).join("equipment_slots.ron");
    match std::fs::read_to_string(&slots) {
        Ok(source) => match super::install_equipment_slot_schema(&source) {
            Ok(()) => engine_content::log_info!("datapack", "loaded {}", slots.display()),
            Err(e) => engine_content::log_warn!("datapack", "refused {}: {e}", slots.display()),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => engine_content::log_warn!("datapack", "refused {}: {e}", slots.display()),
    }
    let armor = save_dir.join(DIR).join("armor_values.ron");
    if let Ok(source) = std::fs::read_to_string(&armor) {
        match super::install_armor_values(&source) {
            Ok(n) => engine_content::log_info!("datapack", "loaded {} ({n} rows)", armor.display()),
            Err(e) => engine_content::log_warn!("datapack", "refused {}: {e}", armor.display()),
        }
    }
    let path = save_dir.join(DIR).join(RECIPES_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => return engine_content::log_warn!("datapack", "refused {}: {e}", path.display()),
    };
    match parse_recipes(&text) {
        Ok(_) if TAKEN.load(Ordering::Acquire) => {
            engine_content::log_warn!("datapack", "refused {}: recipes already built", path.display());
        }
        Ok(rows) => {
            let count = rows.hand.len() + rows.bench.len() + rows.crystal_tech.len() + rows.facility.len();
            if let Ok(mut pending) = PENDING.lock() {
                *pending = Some(rows);
                engine_content::log_info!("datapack", "loaded {} ({count} recipes)", path.display());
            }
        }
        Err(e) => engine_content::log_warn!("datapack", "refused {}: {e}", path.display()),
    }
}

/// The override for the recipe table build, once; `None` keeps the built-in file.
pub(super) fn take_recipes() -> Option<RecipeTableRows> {
    TAKEN.store(true, Ordering::Release);
    PENDING.lock().ok().and_then(|mut p| p.take())
}

/// Parses `recipes.ron` text with the built-in row types and checks pattern keys.
pub(super) fn parse_recipes(text: &str) -> Result<RecipeTableRows, String> {
    let rows: RecipeTableRows = ron::from_str(text).map_err(|e| e.to_string())?;
    for row in rows.hand.iter().chain(&rows.bench).chain(&rows.crystal_tech).chain(&rows.facility).chain(&rows.electrical).chain(&rows.appended) {
        check(row)?;
    }
    Ok(rows)
}

fn check(row: &RecipeRow) -> Result<(), String> {
    if row.output.count == 0 {
        return Err(format!("{}: output count is 0", row.name));
    }
    if row.pattern.is_empty() && row.ingredients.iter().any(|&(_, count)| count == 0) {
        return Err(format!("{}: ingredient count is 0", row.name));
    }
    if row.pattern.is_empty() && row.ingredients.is_empty() {
        return Err(format!("{}: no pattern or ingredients", row.name));
    }
    for ch in row.pattern.iter().flat_map(|r| r.chars()).filter(|&ch| ch != ' ') {
        if !row.key.iter().any(|(k, _)| *k == ch) {
            return Err(format!("{}: pattern key '{ch}' is not defined", row.name));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_recipes_parse_as_an_override() {
        let rows = parse_recipes(super::super::RECIPES_RON).unwrap();
        assert!(!rows.hand.is_empty() && !rows.bench.is_empty());
    }

    #[test]
    fn broken_overrides_are_refused() {
        assert!(parse_recipes("(hand: [], bench: [").is_err());
        let undefined_key = r##"(hand: [(name: "X", output: (item: Block(Stone), count: 1),
            pattern: ["#"], description: "")], bench: [], crystal_tech: [])"##;
        let err = parse_recipes(undefined_key).err().unwrap_or_default();
        assert!(err.contains("pattern key"), "{err}");
    }

    #[test]
    fn missing_folder_installs_nothing() {
        let dir = std::env::temp_dir().join(format!("voxel-datapack-none-{}", std::process::id()));
        install(&dir);
        assert!(PENDING.lock().unwrap().is_none());
    }
}
