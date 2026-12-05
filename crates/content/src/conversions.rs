//! `assets/conversions.ron`: labelled fictional conversions with explicit consumable, yield and
//! remainder accounting. Loading rejects any closed cycle whose product exceeds 1 (profit).
use serde::{Deserialize, Serialize};

const FILE: &str = "assets/conversions.ron";
pub const CONVERSIONS_RON: &str = include_str!("../../../assets/conversions.ron");

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Conversion {
    /// Player-facing label marking the conversion as fictional.
    pub label: String,
    pub consumable: String,
    pub consumed: u32,
    pub product: String,
    pub yield_units: u32,
    /// Units of `consumable` handed back when a batch is interrupted.
    pub remainder: u32,
}

impl Conversion {
    /// Units returned if interrupted after `done` of `consumed` steps: unspent input plus remainder rule.
    pub fn refund_on_interrupt(&self, done: u32) -> u32 {
        self.consumed.saturating_sub(done.min(self.consumed))
            + if done >= self.consumed { self.remainder } else { 0 }
    }
}

impl Conversion {
    /// Whole batches from `available` input: (batches, produced units, unspent input). Input is conserved.
    pub fn run_batches(&self, available: u32) -> (u32, u32, u32) {
        let n = available / self.consumed.max(1);
        (n, n.saturating_mul(self.yield_units), available - n * self.consumed.max(1))
    }
}

fn has_profit_cycle(rows: &[Conversion], start: usize, at: usize, num: u128, den: u128, seen: &mut Vec<usize>) -> bool {
    for (i, r) in rows.iter().enumerate() {
        if r.consumable != rows[at].product || seen.contains(&i) && i != start {
            continue;
        }
        let (n, d) = (num * r.yield_units as u128, den * r.consumed.max(1) as u128);
        if r.product == rows[start].consumable {
            if n > d {
                return true;
            }
        } else if seen.len() < 8 {
            seen.push(i);
            let hit = has_profit_cycle(rows, start, i, n, d, seen);
            seen.pop();
            if hit {
                return true;
            }
        }
    }
    false
}

pub fn parse(text: &str) -> Result<Vec<Conversion>, Vec<String>> {
    let rows: Vec<Conversion> = ron::from_str(text).map_err(|e| vec![format!("{FILE}:{e}")])?;
    let mut errors = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        if r.consumed == 0 || r.yield_units == 0 || r.label.trim().is_empty() {
            errors.push(format!("{FILE}: row {} needs a label, consumed > 0 and yield > 0", i + 1));
        }
        if r.remainder > r.consumed {
            errors.push(format!("{FILE}: row {} remainder exceeds consumed", i + 1));
        }
        let mut seen = vec![i];
        if has_profit_cycle(&rows, i, i, r.yield_units as u128, r.consumed.max(1) as u128, &mut seen) {
            errors.push(format!("{FILE}: row {} starts a profitable closed cycle", i + 1));
        }
    }
    if errors.is_empty() { Ok(rows) } else { Err(errors) }
}

pub fn load() -> Result<Vec<Conversion>, Vec<String>> {
    parse(CONVERSIONS_RON)
}

/// Validated fictional conversion rows, loaded once. `None` when the table fails validation.
pub fn table() -> Option<&'static [Conversion]> {
    static T: std::sync::OnceLock<Option<Vec<Conversion>>> = std::sync::OnceLock::new();
    T.get_or_init(|| load().ok()).as_deref()
}
