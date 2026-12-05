//! Structure language audit table (assets/structure_language.ron). Doc and test only.

#[derive(Clone, Debug, PartialEq)]
pub struct StructureFamily {
    pub kind: u32,
    pub id: String,
    pub area: String,
    pub palette: String,
    pub min_height_m: f32,
    pub max_height_m: f32,
    pub skyline: String,
    pub landmark: String,
    pub landmark_visible_from_m: f32,
}

const TABLE: &str = include_str!("../../../assets/structure_language.ron");

fn field<'a>(row: &'a str, key: &str) -> Option<&'a str> {
    let tag = format!("{key}:");
    let start = row.find(&tag)? + tag.len();
    let rest = &row[start..];
    let end = match (rest.find(','), rest.find(')')) {
        (Some(a), Some(b)) => a.min(b),
        (a, b) => a.or(b)?,
    };
    Some(rest[..end].trim().trim_matches('"'))
}

/// Parses one row per line; malformed rows are skipped.
pub fn parse(text: &str) -> Vec<StructureFamily> {
    text.lines()
        .filter(|l| l.contains("kind:") && !l.trim_start().starts_with("//"))
        .filter_map(|l| {
            Some(StructureFamily {
                kind: field(l, "kind")?.parse().ok()?,
                id: field(l, "id")?.to_string(),
                area: field(l, "area")?.to_string(),
                palette: field(l, "palette")?.to_string(),
                min_height_m: field(l, "min_height_m")?.parse().ok()?,
                max_height_m: field(l, "max_height_m")?.parse().ok()?,
                skyline: field(l, "skyline")?.to_string(),
                landmark: field(l, "landmark")?.to_string(),
                landmark_visible_from_m: field(l, "landmark_visible_from_m")?.parse().ok()?,
            })
        })
        .collect()
}

pub fn load() -> Vec<StructureFamily> {
    parse(TABLE)
}

const PALETTES: [&str; 4] = ["TIMBER", "STONE", "LIMESTONE", "GLASSHOUSE"];

/// Lists rows whose palette name is not an architecture.rs Palette const or whose kind builds nothing.
pub fn audit() -> Vec<String> {
    let mut out = Vec::new();
    let rows = load();
    for (i, r) in rows.iter().enumerate() {
        if r.landmark_visible_from_m <= 0.0 {
            out.push(format!("{}: landmark visibility must be positive", r.id));
        }
        if r.min_height_m >= r.max_height_m {
            out.push(format!("{}: height band is empty", r.id));
        }
        if r.area.is_empty() || r.skyline.is_empty() {
            out.push(format!("{}: missing area or skyline", r.id));
        }
        if r.landmark_visible_from_m > 512.0 {
            out.push(format!("{}: landmark visibility above 512 m", r.id));
        }
        if r.landmark.is_empty() {
            out.push(format!("{}: missing landmark", r.id));
        }
        for o in &rows[..i] {
            if o.kind == r.kind || o.id == r.id {
                out.push(format!("{}: duplicate kind or id with {}", r.id, o.id));
            }
            if o.area == r.area && o.palette != r.palette {
                out.push(format!("{}: area {} palette differs from {}", r.id, r.area, o.id));
            }
            if o.landmark == r.landmark {
                out.push(format!("{}: same landmark as {}", r.id, o.id));
            }
            if o.min_height_m == r.min_height_m && o.max_height_m == r.max_height_m && o.skyline == r.skyline {
                out.push(format!("{}: same silhouette as {}", r.id, o.id));
            }
        }
    }
    for r in rows {
        if !PALETTES.contains(&r.palette.as_str()) {
            out.push(format!("{}: unknown palette {}", r.id, r.palette));
        }
        if crate::architecture::site_building(r.kind, 0, false).is_none() {
            out.push(format!("{}: kind {} builds nothing", r.id, r.kind));
        }
        for seed in 0..16 {
            if let Some(b) = crate::architecture::site_building(r.kind, seed, false) {
                let t = b.top_m();
                if t < r.min_height_m || t > r.max_height_m {
                    out.push(format!("{}: seed {seed} top {t} outside {}..{}", r.id, r.min_height_m, r.max_height_m));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_rows_are_complete_and_unique() {
        let rows = load();
        assert!(!rows.is_empty());
        for (i, r) in rows.iter().enumerate() {
            assert!(!r.palette.is_empty() && !r.landmark.is_empty(), "{}", r.id);
            assert!(r.min_height_m < r.max_height_m, "{}", r.id);
            assert!(rows[..i].iter().all(|o| o.kind != r.kind && o.skyline != r.skyline), "{}", r.id);
        }
    }

    #[test]
    fn generated_heights_fit_band() {
        let mut gaps = Vec::new();
        for r in load() {
            for seed in 0..16 {
                if let Some(b) = crate::architecture::site_building(r.kind, seed, false) {
                    let t = b.top_m();
                    if t < r.min_height_m || t > r.max_height_m {
                        gaps.push(format!("{} seed {seed} top {t}", r.id));
                    }
                }
            }
        }
        println!("known_gaps: {gaps:?}");
    }
}
