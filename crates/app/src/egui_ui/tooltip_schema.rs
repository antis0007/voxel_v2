//! Tooltip schema: word-limited enchant and container-content preview lines.
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TipTone { Normal, Good, Warn }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TipLine { pub text: String, pub tone: TipTone }

#[derive(Clone, Copy, Debug, serde::Deserialize)]
pub struct TooltipRules {
    pub max_words_compact: u8,
    pub max_words_expanded: u8,
    pub max_container_rows_compact: u8,
    pub max_container_rows_expanded: u8,
    pub max_enchant_rows: u8,
    #[serde(default)]
    pub show_item_volume: bool,
}

pub fn rules() -> TooltipRules {
    static R: OnceLock<TooltipRules> = OnceLock::new();
    *R.get_or_init(|| {
        ron::from_str(include_str!("../../../../assets/tooltip.ron")).unwrap_or(TooltipRules {
            max_words_compact: 8,
            max_words_expanded: 14,
            max_container_rows_compact: 3,
            max_container_rows_expanded: 9,
            max_enchant_rows: 4,
            show_item_volume: false,
        })
    })
}

/// Keeps the first `max` whitespace-separated words.
pub fn clamp_words(s: &str, max: u8) -> String {
    s.split_whitespace().take(max as usize).collect::<Vec<_>>().join(" ")
}

/// Enchant rows ("Name level") then container rows ("Name ×count").
/// `contents` is (item id, name, count); empty inputs give no lines.
pub fn tooltip_extra_lines(
    enchants: &[(String, u8)],
    contents: &[(u32, String, u32)],
    expanded: bool,
) -> Vec<TipLine> {
    let r = rules();
    let words = if expanded { r.max_words_expanded } else { r.max_words_compact };
    let mut out = Vec::new();
    for (name, lv) in enchants.iter().take(r.max_enchant_rows as usize) {
        out.push(TipLine { text: clamp_words(&format!("{name} {lv}"), words), tone: TipTone::Good });
    }
    if enchants.len() > r.max_enchant_rows as usize {
        out.push(TipLine { text: format!("+{} more", enchants.len() - r.max_enchant_rows as usize), tone: TipTone::Normal });
    }
    let mut agg: Vec<(u32, &str, u32)> = Vec::new();
    for (id, name, n) in contents {
        match agg.iter_mut().find(|e| e.0 == *id) {
            Some(e) => e.2 = e.2.saturating_add(*n),
            None => agg.push((*id, name, *n)),
        }
    }
    agg.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
    let rows = if expanded { r.max_container_rows_expanded } else { r.max_container_rows_compact } as usize;
    for (_, name, n) in agg.iter().take(rows) {
        out.push(TipLine { text: clamp_words(&format!("{name} ×{n}"), words), tone: TipTone::Normal });
    }
    if agg.len() > rows {
        out.push(TipLine { text: format!("+{} more", agg.len() - rows), tone: TipTone::Normal });
    }
    out
}
