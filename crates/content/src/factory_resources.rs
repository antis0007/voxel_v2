//! Existing factory resource identities shared with authoring tools.
pub const RESOURCE_COUNT: usize = 38;
pub const NAMES: [&str; RESOURCE_COUNT] = [
    "Copper ore",
    "Tin ore",
    "Iron ore",
    "Coal",
    "Lumen fibre",
    "Resonant crystal",
    "Copper ingots",
    "Tin ingots",
    "Iron ingots",
    "Copper dust",
    "Tin dust",
    "Iron dust",
    "Circuit boards",
    "Fungal biomass",
    "Bronze ingots",
    "Steel ingots",
    "Induction coils",
    "Arcane cores",
    "Wild essence",
    "Coal coke",
    "Creosote oil",
    "Bio-ethanol",
    "Gold Concentrate",
    "Gold Ingot",
    "Feathers",
    "Charcoal",
    "Cordwood",
    "Brine",
    "Hydrogen",
    "Chlorine",
    "Lithium",
    "Tree sap",
    "Rubber",
    "Crude oil",
    "Heavy oil",
    "Light oil",
    "Sulfur",
    "Plastic",
];

const SOURCE: &str = include_str!("../../../assets/resources.ron");

/// One factory resource. Its index in [`ResourceTable::resources`] is its
/// `Item::Resource` id.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ResourceDef {
    /// Stable lowercase id (`copper_ore`); data files may refer to it.
    pub key: String,
    /// Player-visible label.
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ResourceTable {
    pub resources: Vec<ResourceDef>,
    // (material key, display name, (form, stable item id) pairs)
    material_forms: Option<Vec<(String, String, Vec<(String, usize)>)>>,
}

impl ResourceTable {
    /// Id of the resource with this key.
    pub fn id(&self, key: &str) -> Option<usize> {
        self.resources.iter().position(|r| r.key == key)
    }
}

fn parse(source: &str) -> Result<ResourceTable, String> {
    let table: ResourceTable = ron::from_str(source).map_err(|e| e.to_string())?;
    if table.resources.is_empty() {
        return Err("no resources".into());
    }
    if table.resources.len() > usize::from(u8::MAX) {
        return Err(format!("{} resources exceed the u8 id space", table.resources.len()));
    }
    let mut keys = std::collections::HashSet::new();
    for r in &table.resources {
        let valid = !r.key.is_empty()
            && r.key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        if !valid {
            return Err(format!("invalid key {:?}", r.key));
        }
        if !keys.insert(r.key.as_str()) {
            return Err(format!("duplicate key {}", r.key));
        }
        if r.name.trim().is_empty() {
            return Err(format!("empty name for {}", r.key));
        }
    }
    table.expand_material_forms(source)
}

impl ResourceTable {
    /// Material key declared for this resource ID, if the resource is a material form.
    pub fn material_for_resource(&self, id: usize) -> Option<&str> {
        self.material_forms.as_ref()?.iter().find_map(|(key, _, forms)| {
            forms.iter().any(|(_, form_id)| *form_id == id).then_some(key.as_str())
        })
    }

    /// Keys of every material declared in `material_forms`, in authored order.
    pub fn material_keys(&self) -> impl Iterator<Item = &str> + '_ {
        self.material_forms.iter().flatten().map(|(key, _, _)| key.as_str())
    }

    /// Stable resource ID assigned to a named form of this material.
    pub fn material_form_id(&self, material: &str, form: &str) -> Option<usize> {
        self.material_forms.as_ref()?.iter().find_map(|(key, _, forms)| {
            if key != material {
                return None;
            }
            forms.iter().find_map(|(name, id)| (name == form).then_some(*id))
        })
    }

    fn expand_material_forms(mut self, source: &str) -> Result<Self, String> {
        let Some(declarations) = &self.material_forms else {
            return Ok(self);
        };
        // Validator errors cite the RON line that declares the material.
        let line = |material: &str| {
            let needle = format!("(\"{material}\",");
            source.lines().position(|text| text.contains(&needle))
                .map_or_else(|| "line ?".to_string(), |index| format!("line {}", index + 1))
        };
        let mut materials = std::collections::HashSet::new();
        let mut claims = std::collections::BTreeMap::new();
        for (material, name, forms) in declarations {
            let line = line(material);
            if material.is_empty()
                || !material.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                || name.trim().is_empty()
            {
                return Err(format!("{line}: material {material:?} forms: invalid material key or display name"));
            }
            if !materials.insert(material.as_str()) {
                return Err(format!("material {material} forms: duplicate material key, first declared at {line}"));
            }
            let mut seen_forms = std::collections::HashSet::new();
            for (form, id) in forms {
                let at = format!("{line}: material {material}, form {form}");
                let (key_suffix, name_suffix) = match form.as_str() {
                    "ore" => ("ore", "ore"),
                    "ingot" => ("ingots", "ingots"),
                    "dust" => ("dust", "dust"),
                    "plate" => ("plates", "plates"),
                    _ => return Err(format!("{at}: unsupported form (expected ore, dust, ingot or plate)")),
                };
                if !seen_forms.insert(form.as_str()) {
                    return Err(format!("{at}: duplicate form"));
                }
                if *id >= RESOURCE_COUNT {
                    return Err(format!("{at}: resource ID {id} is outside the save layout"));
                }
                let row = ResourceDef {
                    key: format!("{material}_{key_suffix}"),
                    name: format!("{name} {name_suffix}"),
                };
                let saved_id = match row.key.as_str() {
                    "copper_ore" => Some(0),
                    "copper_ingots" => Some(6),
                    "copper_dust" => Some(9),
                    _ => None,
                };
                if let Some(saved_id) = saved_id {
                    if *id != saved_id {
                        return Err(format!("{at}: resource ID {id} would change saved ID {saved_id}"));
                    }
                }
                let authored = self.id(&row.key);
                if let Some(index) = authored {
                    if self.resources[index] != row {
                        return Err(format!("{at}: key {} conflicts with authored name {:?}", row.key, self.resources[index].name));
                    }
                }
                if let Some((_, other, _)) = claims.insert(*id, (row, at.clone(), authored.is_some())) {
                    return Err(format!("{at}: resource ID {id} is also claimed by {other}"));
                }
            }
            // Every material converges on an ingot; ore-bearing metals also need
            // dust to crush into. Alloys made in a kiln declare no ore.
            if !seen_forms.contains("ingot") {
                return Err(format!("{line}: material {material}, form ingot: missing; every material needs an ingot form"));
            }
            if seen_forms.contains("ore") && !seen_forms.contains("dust") {
                return Err(format!("{line}: material {material}, form dust: missing form required for an ore-bearing metal"));
            }
        }

        // Authored rows omit generated slots. Insert in ID order to reconstruct
        // the same layout used by inventory items, recipes and factory buffers.
        for (&id, (row, at, authored)) in &claims {
            if *authored {
                continue;
            }
            if self.resources.len() >= RESOURCE_COUNT {
                return Err(format!("{at}: resource ID {id} conflicts with the occupied save layout"));
            }
            if id > self.resources.len() {
                return Err(format!("{at}: resource ID {id} leaves an unresolved slot"));
            }
            self.resources.insert(id, row.clone());
        }
        for (&id, (row, at, _)) in &claims {
            if self.resources.get(id) != Some(row) {
                return Err(format!("{at}: resource ID {id} conflicts with the authored position of {}", row.key));
            }
        }
        Ok(self)
    }
}

/// Validates candidate factory resources against the layout required by saves.
/// Call before publishing candidate `assets/resources.ron` content.
pub fn validate_resource_table(source: &str) -> Result<ResourceTable, String> {
    let table = parse(source)?;
    if table.resources.len() != RESOURCE_COUNT {
        return Err(format!(
            "resource count {} must match save layout count {RESOURCE_COUNT}",
            table.resources.len()
        ));
    }
    for (id, (row, name)) in table.resources.iter().zip(NAMES).enumerate() {
        if row.name != name {
            return Err(format!("resource {id} moved or was renamed: expected {name:?}, got {:?}", row.name));
        }
    }
    for form in ["ore", "ingot", "dust"] {
        if table.material_form_id("copper", form).is_none() {
            return Err(format!("missing copper {form} form"));
        }
    }
    Ok(table)
}

/// The parsed `assets/resources.ron`, loaded once with the layout required by saves.
pub fn resource_table() -> &'static ResourceTable {
    static TABLE: std::sync::OnceLock<ResourceTable> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| validate_resource_table(SOURCE).unwrap_or_else(|e| panic!("assets/resources.ron: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resources_ron_parses() {
        assert!(parse(SOURCE).is_ok(), "{:?}", parse(SOURCE).err());
    }

    /// Ids are row indices and saves store them, so the legacy rows must
    /// keep their order forever. New rows go after them.
    #[test]
    fn resources_ron_keeps_legacy_order() {
        let table = parse(SOURCE).unwrap();
        assert!(table.resources.len() >= RESOURCE_COUNT);
        for (i, name) in NAMES.iter().enumerate() {
            assert_eq!(table.resources[i].name, *name, "resource {i} moved or renamed");
        }
    }

    /// Until the save stores its own resource count (plan step 3), an extra
    /// row would change the save layout without a version bump.
    #[test]
    fn resources_ron_matches_save_width() {
        assert_eq!(parse(SOURCE).unwrap().resources.len(), RESOURCE_COUNT);
    }

    #[test]
    fn resources_ron_rejects_bad_rows() {
        assert!(parse("(resources: [])").is_err());
        assert!(parse(r#"(resources: [(key: "a", name: "A"), (key: "a", name: "B")])"#).is_err());
        assert!(parse(r#"(resources: [(key: "Bad Key", name: "A")])"#).is_err());
        assert!(parse(r#"(resources: [(key: "a", name: " ")])"#).is_err());
    }

    #[test]
    fn resources_ron_round_trips() {
        let table = parse(SOURCE).unwrap();
        let text = ron::to_string(&table).unwrap();
        assert_eq!(parse(&text).unwrap(), table);
    }
}
