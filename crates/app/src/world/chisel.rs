//! Chisel variant groups (parity L138): a chiselled block cycles through up to
//! `MAX_VARIANTS` shapes from assets/chisel_variants.ron and keeps its material.
//! Read by the recipe book shape list (`chisel_shapes` preference, default off);
//! The Chisel tool (`use_held`) cycles a cell's shape index in a session-only
//! store; block edits (`World::set_many`) forget it and building a world clears it
//! (`forget_all`). Nothing is saved or drawn yet.
//! The tool is crafted by hand (assets/recipes.ron "Chisel": ingot over two planks).
use serde::Deserialize;
use std::sync::LazyLock;

pub const MAX_VARIANTS: u8 = 24;
const CHISEL_RON: &str = include_str!("../../../../assets/chisel_variants.ron");

#[derive(Deserialize)]
pub struct Group {
    pub material: String,
    pub variants: u8,
}

#[derive(Deserialize)]
pub struct Table {
    pub shapes: Vec<String>,
    pub groups: Vec<Group>,
}

static TABLE: LazyLock<Table> = LazyLock::new(|| ron::from_str(CHISEL_RON).unwrap_or(Table { shapes: Vec::new(), groups: Vec::new() }));

/// Number of variants for a material (1 when it cannot be chiselled).
pub fn variant_count(material: &str) -> u8 {
    let table = &*TABLE;
    table
        .groups
        .iter()
        .find(|g| g.material == material)
        .map(|g| g.variants.clamp(1, MAX_VARIANTS).min(table.shapes.len().min(MAX_VARIANTS as usize) as u8).max(1))
        .unwrap_or(1)
}

/// Next variant index when chiselling; wraps to 0. Material is unchanged.
pub fn cycle(material: &str, index: u8) -> u8 {
    (index.saturating_add(1)) % variant_count(material)
}

/// Previous variant index (sneak use); 0 wraps to the last shape. Material is unchanged.
pub fn cycle_back(material: &str, index: u8) -> u8 {
    let n = variant_count(material);
    (index.min(n - 1) + n - 1) % n
}

/// Shape name for a variant index, if the group has it.
pub fn shape_name(material: &str, index: u8) -> Option<&'static str> {
    if index >= variant_count(material) {
        return None;
    }
    TABLE.shapes.get(index as usize).map(String::as_str)
}

/// Shape names a material cycles through, index order, at most `MAX_VARIANTS`.
pub fn shapes_for(material: &str) -> Vec<&'static str> {
    (0..variant_count(material).min(MAX_VARIANTS)).filter_map(|i| shape_name(material, i)).collect()
}

/// 0 unread, 1 shown, 2 hidden.
static SHAPES_PREF: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
const SHAPES_PREF_FILE: &str = "chisel_shapes.pref";

fn shapes_pref_path() -> std::path::PathBuf {
    super::storage::save_directory().join(SHAPES_PREF_FILE)
}

/// Recipe-book shape list switch: the `chisel_shapes` preference (default off).
pub fn shapes_enabled() -> bool {
    use std::sync::atomic::Ordering;
    match SHAPES_PREF.load(Ordering::Relaxed) {
        0 => {
            let shown = std::fs::read(shapes_pref_path()).is_ok_and(|b| b.first() == Some(&b'1'));
            SHAPES_PREF.store(if shown { 1 } else { 2 }, Ordering::Relaxed);
            shown
        }
        v => v == 1,
    }
}

/// Sets and stores the `chisel_shapes` preference; a failed write keeps it for this session.
pub fn set_shapes_enabled(shown: bool) {
    SHAPES_PREF.store(if shown { 1 } else { 2 }, std::sync::atomic::Ordering::Relaxed);
    let written = std::fs::create_dir_all(super::storage::save_directory())
        .and_then(|()| std::fs::write(shapes_pref_path(), if shown { b"1" } else { b"0" }));
    if let Err(e) = written {
        eprintln!("[chisel] Cannot write chisel shapes preference: {e}");
    }
}

/// The chisel tool item.
pub const CHISEL: crate::world::inventory::Item = crate::world::inventory::Item::Tool(21);
/// Session-only store cap; the oldest cell key is dropped past it.
const MAX_CHISELLED: usize = 4096;

/// Session-only shape index per cell, with the material it was cut from.
/// Nothing is saved or sent over the network in this slice.
static CHISELLED: std::sync::Mutex<std::collections::BTreeMap<[i32; 3], (String, u8)>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Shape index stored for a cell; 0 when unset or the cell's material changed.
pub fn shape_index(cell: [i32; 3], material: &str) -> u8 {
    CHISELLED
        .lock()
        .ok()
        .and_then(|m| m.get(&cell).filter(|(mat, _)| mat == material).map(|(_, i)| *i))
        .unwrap_or(0)
}

/// One chisel use on a cell: cycles its shape index and stores it. A stored
/// index from another material is discarded first. Returns the new index.
pub fn use_chisel(cell: [i32; 3], material: &str) -> u8 {
    use_chisel_dir(cell, material, false)
}

/// One chisel use; `back` steps to the previous shape (sneak use) instead of the next.
pub fn use_chisel_dir(cell: [i32; 3], material: &str, back: bool) -> u8 {
    let Ok(mut map) = CHISELLED.lock() else {
        return 0;
    };
    let current = map.get(&cell).filter(|(mat, _)| mat == material).map_or(0, |(_, i)| *i);
    let next = if back { cycle_back(material, current) } else { cycle(material, current) };
    if next == 0 {
        map.remove(&cell);
    } else {
        if map.len() >= MAX_CHISELLED && !map.contains_key(&cell) {
            map.pop_first();
        }
        map.insert(cell, (material.to_string(), next));
    }
    ANY_CHISELLED.store(!map.is_empty(), std::sync::atomic::Ordering::Relaxed);
    next
}

/// True while the session store holds any cell; lets block edits skip the lock.
static ANY_CHISELLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Block edits forget the edited cells' shapes, so a broken and replaced block
/// of the same material starts plain. No lock is taken while the store is empty.
pub fn forget_edited(cells: impl IntoIterator<Item = [i32; 3]>) {
    if !ANY_CHISELLED.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    if let Ok(mut map) = CHISELLED.lock() {
        for cell in cells {
            map.remove(&cell);
        }
        ANY_CHISELLED.store(!map.is_empty(), std::sync::atomic::Ordering::Relaxed);
    }
}

/// Shape name for the look-at panel: only while `chisel_shapes` is on and the
/// cell holds a non-plain shape cut from its current material.
pub fn look_shape(cell: [i32; 3], block: crate::material::BlockId) -> Option<&'static str> {
    if !shapes_enabled() {
        return None;
    }
    stored_shape(cell, crate::world::inventory::Item::Block(block).name())
}

/// Stored non-plain shape name for a cell of `material`, ignoring the preference.
pub fn stored_shape(cell: [i32; 3], material: &str) -> Option<&'static str> {
    let index = shape_index(cell, material);
    if index == 0 { None } else { shape_name(material, index) }
}

/// Number of cells holding a non-plain shape this session.
pub fn stored_count() -> usize {
    CHISELLED.lock().map_or(0, |m| m.len())
}

/// Forgets every stored shape; called when a world is built or loaded, since
/// the session store is keyed by cell alone and would leak into another world.
pub fn forget_all() {
    if let Ok(mut map) = CHISELLED.lock() {
        map.clear();
    }
    ANY_CHISELLED.store(false, std::sync::atomic::Ordering::Relaxed);
}

/// Forgets a cell's stored shape (headless checks start from the plain block).
pub fn clear_cell(cell: [i32; 3]) {
    if let Ok(mut map) = CHISELLED.lock() {
        map.remove(&cell);
    }
}

/// Status line after a cut: material, shape name and its 1-based position in
/// the group, e.g. `Stone · Tiles 4/12`.
pub fn status_text(material: &str, index: u8) -> String {
    let count = variant_count(material);
    let index = index.min(count - 1);
    let shape = shape_name(material, index).unwrap_or("Plain");
    format!("{material} · {shape} {}/{count}", u16::from(index) + 1)
}

/// Chisel use from the held tool; does nothing while `chisel_shapes` is off.
/// The status line shows the material and its new shape name. `back` (sneak
/// use) steps to the previous shape. Each cut wears the chisel in hotbar `slot`
/// by one use (assets/progression.ron `Tool(21)`); creative modes skip wear.
pub fn use_held(world: &mut super::World, eye_m: glam::Vec3, forward: glam::Vec3, back: bool, slot: usize) {
    if !shapes_enabled() {
        return;
    }
    let reach = 5.0 / world.voxel_scale.meters();
    let Some((cell, _)) = super::raycast_block(world, eye_m / world.voxel_scale.meters(), forward, reach) else {
        return;
    };
    let block = world.get(cell);
    if !block.is_solid() {
        return;
    }
    let material = crate::world::inventory::Item::Block(block).name();
    if variant_count(material) <= 1 {
        world.expedition.say(format!("{material} · Cannot Be Chiselled"));
        return;
    }
    let index = use_chisel_dir(cell.to_array(), material, back);
    world.expedition.say(status_text(material, index));
    if let Ok(i) = u8::try_from(slot) {
        super::progression::spend(world, super::progression::Slot::Hotbar(i), 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_for_matches_variant_count() {
        for m in ["Stone", "Planks", "Sandstone", "Dirt"] {
            assert_eq!(shapes_for(m).len(), variant_count(m) as usize, "{m}");
        }
        assert_eq!(shapes_for("Dirt").len(), 1);
    }
}
