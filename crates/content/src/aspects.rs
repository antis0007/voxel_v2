//! `assets/aspects.ron`: six primal aspects, compound aspects built from primal
//! pairs, and aspect tags on blocks/items by name. Query only; not yet saved or shown in UI.
use serde::Deserialize;
use std::sync::OnceLock;

pub const ASPECTS_RON: &str = include_str!("../../../assets/aspects.ron");

#[derive(Clone, Debug, Deserialize)]
pub struct Compound {
    pub name: String,
    pub parents: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Tag {
    pub name: String,
    pub aspects: Vec<(String, u32)>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Table {
    pub primals: Vec<String>,
    pub compounds: Vec<Compound>,
    pub tags: Vec<Tag>,
}

impl Table {
    pub fn parse(text: &str) -> Result<Table, String> {
        let t: Table = ron::from_str(text).map_err(|e| format!("assets/aspects.ron:{e}"))?;
        if t.primals.len() != 6 {
            return Err("assets/aspects.ron: need exactly 6 primals".into());
        }
        for c in &t.compounds {
            if c.parents.len() != 2 {
                return Err(format!("assets/aspects.ron: compound {} needs two parents", c.name));
            }
            if c.parents.iter().any(|p| !t.primals.contains(p)) {
                return Err(format!("assets/aspects.ron: compound {} has non-primal parent", c.name));
            }
        }
        for tag in &t.tags {
            if tag.aspects.iter().any(|(a, _)| !t.is_known(a)) {
                return Err(format!("assets/aspects.ron: tag {} names unknown aspect", tag.name));
            }
        }
        Ok(t)
    }

    pub fn is_known(&self, a: &str) -> bool {
        self.primals.iter().any(|p| p == a) || self.compounds.iter().any(|c| c.name == a)
    }

    /// Tagged aspects for a block or item name (as authored).
    pub fn tags_of(&self, name: &str) -> &[(String, u32)] {
        self.tags
            .iter()
            .find(|t| t.name == name)
            .map(|t| t.aspects.as_slice())
            .unwrap_or(&[])
    }

    /// Declared (authored) aspect amount for a name; information only, not measured chemistry.
    pub fn declared_amount(&self, name: &str, aspect: &str) -> u32 {
        self.tags_of(name).iter().filter(|(a, _)| a == aspect).map(|(_, n)| *n).sum()
    }

    /// Primal totals in `primals` order, expanding compounds into their two parents.
    pub fn primal_totals(&self, name: &str) -> Vec<u32> {
        let mut out = vec![0u32; self.primals.len()];
        for (a, n) in self.tags_of(name) {
            let parents: Vec<&String> = match self.compounds.iter().find(|c| &c.name == a) {
                Some(c) => c.parents.iter().collect(),
                None => vec![a],
            };
            for p in parents {
                if let Some(i) = self.primals.iter().position(|x| x == p) {
                    out[i] += n;
                }
            }
        }
        out
    }
}

/// Like `table`, but keeps the parse error text.
pub fn table_result() -> Result<&'static Table, &'static str> {
    static T: OnceLock<Result<Table, String>> = OnceLock::new();
    match T.get_or_init(|| Table::parse(ASPECTS_RON).map_err(|e| format!("{e:?}"))) {
        Ok(t) => Ok(t),
        Err(e) => Err(e.as_str()),
    }
}

pub fn table() -> Option<&'static Table> {
    table_result().ok()
}
