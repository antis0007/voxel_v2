//! Machine processes read from `assets/processes.ron`.
//!
//! One row per machine and recipe id. Recipe ids are saved in placed machines,
//! so the table is keyed by id and rows are appended, never renumbered.
use super::{Kind, blocks::Material, recipes::Process};
use engine_content::factory_resources::RESOURCE_COUNT;

const MAX_INPUTS: usize = 3;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    machine: Kind,
    recipe: usize,
    inputs: Vec<(usize, u32)>,
    #[serde(default)]
    block: Option<String>,
    output: (usize, u32),
    #[serde(default)]
    byproduct: Option<(usize, u32)>,
    /// Optional grinding media: when the machine holds this stack, each batch
    /// spends it and doubles the byproduct (parity A03-08).
    #[serde(default)]
    media: Option<(usize, u32)>,
    ticks: u32,
    power: u32,
    /// Lowest cable tier the machine's network must be to admit this recipe.
    #[serde(default)]
    tier: u32,
    /// Minimum heat level (crucible); 0 means no heat condition.
    #[serde(default)]
    heat: u32,
    /// Backfire chance in 1/256 per completed batch, waste resource and count.
    #[serde(default)]
    risk: Option<(u32, usize, u32)>,
}

/// Parses and checks the table; every problem is reported, not only the first.
pub(super) fn build(text: &str) -> Result<Vec<(Kind, usize, Process)>, Vec<String>> {
    let rows: Vec<Row> = ron::from_str(text).map_err(|error| vec![error.to_string()])?;
    let mut errors = Vec::new();
    let mut table: Vec<(Kind, usize, Process)> = Vec::with_capacity(rows.len());
    for row in rows {
        let at = format!("{:?} recipe {}", row.machine, row.recipe);
        if table.iter().any(|(kind, recipe, _)| (*kind, *recipe) == (row.machine, row.recipe)) {
            errors.push(format!("{at}: listed twice"));
        }
        if row.inputs.len() > MAX_INPUTS {
            errors.push(format!("{at}: more than {MAX_INPUTS} inputs"));
        }
        for (index, &(resource, _)) in row.inputs.iter().enumerate() {
            if row.inputs[..index].iter().any(|&(item, _)| item == resource) {
                errors.push(format!("{at}: input resource {resource} is listed twice"));
            }
        }
        for &(resource, count) in row.inputs.iter().chain(std::iter::once(&row.output)).chain(row.byproduct.iter()) {
            if resource >= RESOURCE_COUNT || count == 0 {
                errors.push(format!("{at}: resource {resource} x {count} is outside the resource table or empty"));
            } else if count > super::CAPACITY {
                errors.push(format!("{at}: resource {resource} x {count} exceeds machine buffer capacity"));
            }
        }
        if row.media.is_some() && row.byproduct.is_none() {
            errors.push(format!("{at}: grinding media without a byproduct to boost"));
        }
        if row.media.is_some_and(|(resource, count)| resource >= RESOURCE_COUNT || count == 0
            || row.inputs.iter().any(|&(item, _)| item == resource))
        {
            errors.push(format!("{at}: grinding media is empty, unknown or repeats an input"));
        }
        if row.byproduct.is_some_and(|(resource, _)| resource == row.output.0) {
            errors.push(format!("{at}: byproduct repeats the output resource"));
        }
        if row.risk.is_some_and(|(chance, waste, count)| chance > 256 || waste >= RESOURCE_COUNT || count == 0) {
            errors.push(format!("{at}: backfire risk or waste is out of range"));
        }
        if row.ticks == 0 {
            errors.push(format!("{at}: zero ticks"));
        }
        let block_input = match &row.block {
            None => None,
            Some(name) => {
                let found = Material::ALL.iter().copied().find(|m| format!("{m:?}") == *name);
                if found.is_none() {
                    errors.push(format!("{at}: unknown block material {name}"));
                }
                found
            }
        };
        let mut inputs = [(0, 0); MAX_INPUTS];
        for (slot, input) in inputs.iter_mut().zip(&row.inputs) {
            *slot = *input;
        }
        table.push((row.machine, row.recipe, Process { inputs, block_input, output: row.output, byproduct: row.byproduct, ticks: row.ticks, power: row.power, heat: row.heat, risk: row.risk }));
    }
    if errors.is_empty() { Ok(table) } else { Err(errors) }
}

static TABLE: std::sync::LazyLock<Vec<(Kind, usize, Process)>> = std::sync::LazyLock::new(|| {
    let draft = super::recipes::PROCESS_DRAFT.get().copied();
    let mut table = build(draft.unwrap_or(include_str!("../../../../../assets/processes.ron")))
        .unwrap_or_else(|errors| panic!("assets/processes.ron: {}", errors.join("; ")));
    if draft.is_none() {
        let resources = engine_content::factory_resources::resource_table();
        // Every declared material gets the same chain from its definition
        // (no code per metal): crusher ore -> dust and furnace dust -> ingot,
        // each saved under the recipe id equal to its input resource id.
        // Authored rows win. A missing row copies the first authored row of the
        // chain (batch units, output units, ticks, power, heat) without its
        // byproduct, which belongs to that metal (copper's trace gold).
        for (machine, input_form, output_form) in [
            (Kind::Crusher, "ore", "dust"),
            (Kind::Furnace, "dust", "ingot"),
        ] {
            let mut template: Option<Process> = None;
            for material in resources.material_keys() {
                let (Some(input), Some(output)) = (
                    resources.material_form_id(material, input_form),
                    resources.material_form_id(material, output_form),
                ) else {
                    continue;
                };
                if let Some((_, _, process)) = table.iter().find(|(kind, id, _)| *kind == machine && *id == input) {
                    assert!(process.inputs.iter().any(|&(resource, units)| resource == input && units > 0)
                        && process.output.0 == output,
                        "assets/processes.ron: {machine:?} recipe {input} must turn {material} {input_form} into {material} {output_form}");
                    template.get_or_insert(*process);
                    continue;
                }
                let base = template.unwrap_or_else(|| panic!(
                    "assets/processes.ron: no authored {machine:?} {input_form} -> {output_form} row to derive {material} from"));
                let units = base.inputs.iter().find(|&&(_, units)| units > 0).map_or(64, |&(_, units)| units);
                let mut inputs = [(0, 0); MAX_INPUTS];
                inputs[0] = (input, units);
                table.push((machine, input, Process {
                    inputs,
                    block_input: None,
                    output: (output, base.output.1),
                    byproduct: None,
                    ticks: base.ticks,
                    power: base.power,
                    heat: base.heat,
                    risk: None,
                }));
            }
        }
    }
    table
});

static MEDIA: std::sync::LazyLock<Vec<(Kind, usize, (usize, u32))>> = std::sync::LazyLock::new(|| {
    let text = super::recipes::PROCESS_DRAFT.get().copied()
        .unwrap_or(include_str!("../../../../../assets/processes.ron"));
    ron::from_str::<Vec<Row>>(text).unwrap_or_default().into_iter()
        .filter_map(|row| row.media.map(|media| (row.machine, row.recipe, media)))
        .collect()
});

static TIERS: std::sync::LazyLock<Vec<(Kind, usize, u32)>> = std::sync::LazyLock::new(|| {
    let text = super::recipes::PROCESS_DRAFT.get().copied()
        .unwrap_or(include_str!("../../../../../assets/processes.ron"));
    ron::from_str::<Vec<Row>>(text).unwrap_or_default().into_iter()
        .filter(|row| row.tier > 0)
        .map(|row| (row.machine, row.recipe, row.tier))
        .collect()
});

/// Cable tier this recipe needs; 0 when any powered network will do.
pub(crate) fn min_tier(kind: Kind, recipe: usize) -> u32 {
    TIERS.iter().find(|(k, r, _)| (*k, *r) == (kind, recipe)).map_or(0, |(_, _, tier)| *tier)
}

/// Grinding media `(resource, units per batch)` that doubles this recipe's byproduct.
pub(crate) fn media(kind: Kind, recipe: usize) -> Option<(usize, u32)> {
    MEDIA.iter().find(|(k, r, _)| (*k, *r) == (kind, recipe)).map(|(_, _, media)| *media)
}

/// Process of `kind` at a saved recipe id.
pub(super) fn get(kind: Kind, recipe: usize) -> Option<Process> {
    TABLE.iter().find(|(k, r, _)| (*k, *r) == (kind, recipe)).map(|(_, _, process)| *process)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::factory::recipes::{GOLD_RECIPE, QUARTZ_RECIPE};

    #[test]
    fn the_shipped_table_loads_and_keeps_the_ids_code_refers_to() {
        let table = build(include_str!("../../../../../assets/processes.ron")).unwrap();
        assert_eq!(table.len(), 31);
        assert_eq!(get(Kind::Furnace, GOLD_RECIPE).unwrap().output, (crate::world::factory::GOLD_INGOT, 64));
        for kind in [Kind::Crusher, Kind::Washer] {
            let quartz = get(kind, QUARTZ_RECIPE).unwrap();
            assert_eq!(quartz.block_input, Some(Material::GoldQuartz));
            assert_eq!(quartz.inputs, [(0, 0); 3]);
        }
        assert!(get(Kind::Furnace, 3).is_none());
    }

    #[test]
    fn bad_rows_are_all_reported() {
        let text = r#"[
            (machine: Washer, recipe: 0, inputs: [(0, 64)], output: (9, 192), ticks: 24, power: 12),
            (machine: Washer, recipe: 0, inputs: [(99, 64)], block: Some("Cheese"), output: (9, 0), ticks: 0, power: 12),
        ]"#;
        let errors = build(text).unwrap_err();
        assert_eq!(errors.len(), 5, "{errors:?}");
        assert!(build("[(machine: Toaster, recipe: 0, inputs: [], output: (1, 1), ticks: 1, power: 0)]").is_err());
    }
}
