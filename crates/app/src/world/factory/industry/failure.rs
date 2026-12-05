//! Failure ledger: each energy form has a limit and a loss share. Delivered
//! plus lost always equals input; input above the limit is reported as failure.

#[derive(Clone, Debug, serde::Deserialize)]
pub struct FailureRow {
    pub form: String,
    pub limit: u32,
    pub loss_permille: u16,
    pub failure: String,
    pub residue: String,
    pub cooldown_ticks: u16,
    /// Waste mass a failure leaves in the machine (1000 packs into one waste
    /// item). Zero, the default, leaves nothing.
    #[serde(default)]
    pub residue_mass: u32,
    /// Waste species index the mass is stored under.
    #[serde(default)]
    pub residue_species: u8,
}

/// Waste a failure leaves: species index and the mass that fits in `room`.
/// None when the row leaves nothing, names no valid species or nothing fits.
pub fn residue_for(row: &FailureRow, species_count: usize, room: u32) -> Option<(usize, u32)> {
    let species = usize::from(row.residue_species);
    let mass = row.residue_mass.min(room);
    (species < species_count && mass > 0).then_some((species, mass))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub delivered: u32,
    pub lost: u32,
    pub failure: Option<String>,
}

pub fn parse_ledger(text: &str) -> Result<Vec<FailureRow>, String> {
    ron::from_str(text).map_err(|e| format!("assets/failure_ledger.ron: {e}"))
}

pub fn row_for<'a>(table: &'a [FailureRow], form: &str) -> Option<&'a FailureRow> {
    table.iter().find(|row| row.form == form)
}

/// Integer step: loss is floor(input * permille / 1000); delivered is the rest.
pub fn ledger_step(row: &FailureRow, input: u32) -> Outcome {
    let lost = (input as u64 * row.loss_permille.min(1000) as u64 / 1000) as u32;
    Outcome {
        delivered: input - lost,
        lost,
        failure: (input > row.limit).then(|| row.failure.clone()),
    }
}

/// Cooldown-aware step for one source. While `cooldown` is above zero nothing
/// is delivered, the whole input is lost and the cooldown counts down one step.
/// Input above the limit fails, loses the whole input and starts the cooldown.
/// Delivered plus lost still equals input.
pub fn ledger_step_cooled(row: &FailureRow, input: u32, cooldown: &mut u16) -> Outcome {
    if *cooldown > 0 {
        *cooldown -= 1;
        return Outcome { delivered: 0, lost: input, failure: None };
    }
    if input > row.limit {
        *cooldown = row.cooldown_ticks;
        return Outcome { delivered: 0, lost: input, failure: Some(row.failure.clone()) };
    }
    ledger_step(row, input)
}

/// Running totals for one owner; only ever adds. Invariant: in = out + lost.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ledger {
    pub in_total: u64,
    pub out_total: u64,
    pub lost_total: u64,
    pub failures: u64,
    /// Per-form totals since load, in `FORMS` order (not kept in the file).
    pub by_form: [FormTotals; FORMS.len()],
}

/// Energy forms the ledger tracks separately; the order is the `by_form` index.
pub const FORMS: [&str; 8] = ["kinetic", "electric", "heat", "pressure", "mana", "neutron", "radiation", "exotic"];

/// One form's share of the totals. Invariant: in = out + lost.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FormTotals {
    pub in_total: u64,
    pub out_total: u64,
    pub lost_total: u64,
    pub failures: u64,
}

impl Ledger {
    /// Books into the totals and into the named form's share. A form outside
    /// `FORMS` is booked in the totals only.
    pub fn book_form(&mut self, form: &str, input: u32, out: &Outcome) {
        self.book(input, out);
        let Some(slot) = FORMS.iter().position(|f| *f == form).and_then(|i| self.by_form.get_mut(i)) else { return };
        slot.in_total = slot.in_total.saturating_add(u64::from(input));
        slot.out_total = slot.out_total.saturating_add(u64::from(out.delivered));
        slot.lost_total = slot.lost_total.saturating_add(u64::from(out.lost));
        slot.failures = slot.failures.saturating_add(u64::from(out.failure.is_some()));
    }
    pub fn book(&mut self, input: u32, out: &Outcome) {
        self.in_total = self.in_total.saturating_add(u64::from(input));
        self.out_total = self.out_total.saturating_add(u64::from(out.delivered));
        self.lost_total = self.lost_total.saturating_add(u64::from(out.lost));
        self.failures = self.failures.saturating_add(u64::from(out.failure.is_some()));
    }
    /// Read-only totals for the engine `inspect` world section. `cooling` is
    /// the number of machines still in a failure cooldown.
    pub fn report(&self, cooling: usize) -> serde_json::Value {
        let by_form: serde_json::Map<String, serde_json::Value> = FORMS.iter().zip(self.by_form.iter())
            .map(|(form, t)| ((*form).to_string(), serde_json::json!({"in_total": t.in_total, "out_total": t.out_total,
                "lost_total": t.lost_total, "failures": t.failures,
                "conserved": t.in_total == t.out_total.saturating_add(t.lost_total)})))
            .collect();
        serde_json::json!({"in_total": self.in_total, "out_total": self.out_total, "lost_total": self.lost_total,
            "failures": self.failures, "cooling": cooling, "conserved": self.conserved(), "by_form": by_form})
    }
    pub fn conserved(&self) -> bool {
        self.in_total == self.out_total.saturating_add(self.lost_total)
    }
}

/// The shipped table, parsed once. A table that fails to parse is empty, so
/// every form passes through untouched.
pub fn table() -> &'static [FailureRow] {
    static TABLE: std::sync::OnceLock<Vec<FailureRow>> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        parse_ledger(include_str!("../../../../../../assets/failure_ledger.ron")).unwrap_or_default()
    })
}

/// Ledger totals persist beside the world, not in the save body, so the save
/// version is unchanged. A missing, damaged or unbalanced file means zero totals.
pub const FILE: &str = "failure_ledger.ron";
const FILE_VERSION: u32 = 1;

#[derive(serde::Serialize, serde::Deserialize)]
struct Stored {
    version: u32,
    in_total: u64,
    out_total: u64,
    lost_total: u64,
    failures: u64,
    /// Cooldown steps left per machine cell (x, y, z, steps), sorted. Absent in
    /// files written before cooldowns were kept, which read as none.
    #[serde(default)]
    cooling: Vec<(i32, i32, i32, u16)>,
}

/// Cooldown steps left per machine cell.
pub type Cooling = std::collections::HashMap<glam::IVec3, u16>;

/// Most cooldown entries kept in the file; the rest restart ready.
const MAX_COOLING: usize = 2048;
const MAX_FILE_BYTES: usize = 96 * 1024;

/// Empty bytes for an untouched ledger, so no file is kept for it.
pub fn encode(ledger: &Ledger, cooling: &Cooling) -> Vec<u8> {
    if *ledger == Ledger::default() && cooling.is_empty() {
        return Vec::new();
    }
    let mut cells: Vec<(i32, i32, i32, u16)> =
        cooling.iter().filter(|(_, left)| **left > 0).map(|(p, left)| (p.x, p.y, p.z, *left)).collect();
    cells.sort_unstable();
    cells.truncate(MAX_COOLING);
    let stored = Stored { version: FILE_VERSION, in_total: ledger.in_total, out_total: ledger.out_total,
        lost_total: ledger.lost_total, failures: ledger.failures, cooling: cells };
    ron::to_string(&stored).unwrap_or_default().into_bytes()
}

/// Totals plus the cooldown map. Steps are clamped to the longest cooldown in
/// the shipped table, so a damaged file cannot stall a machine for longer.
pub fn decode_all(bytes: &[u8]) -> Result<(Ledger, Cooling), String> {
    let ledger = decode(bytes)?;
    let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
    let stored: Stored = ron::from_str(text).map_err(|e| e.to_string())?;
    if stored.cooling.len() > MAX_COOLING {
        return Err("Failure ledger file has too many cooldown entries".into());
    }
    let longest = table().iter().map(|row| row.cooldown_ticks).max().unwrap_or(0);
    let cooling = stored.cooling.into_iter()
        .filter_map(|(x, y, z, left)| {
            let left = left.min(longest);
            (left > 0).then(|| (glam::IVec3::new(x, y, z), left))
        })
        .collect();
    Ok((ledger, cooling))
}

pub fn decode(bytes: &[u8]) -> Result<Ledger, String> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err("Failure ledger file exceeds size limit".into());
    }
    let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
    let stored: Stored = ron::from_str(text).map_err(|e| e.to_string())?;
    if stored.version != FILE_VERSION {
        return Err("Unsupported failure ledger file version".into());
    }
    let ledger = Ledger { in_total: stored.in_total, out_total: stored.out_total,
        lost_total: stored.lost_total, failures: stored.failures, ..Ledger::default() };
    if !ledger.conserved() {
        return Err("Failure ledger totals do not balance".into());
    }
    Ok(ledger)
}

/// Replaces the file through a temporary; empty bytes remove it.
pub fn save(world_dir: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let path = world_dir.join(FILE);
    if bytes.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let temporary = path.with_extension("ron.tmp");
    std::fs::write(&temporary, bytes)?;
    std::fs::rename(&temporary, &path)
}

pub fn load(ledger: &mut Ledger, cooling: &mut Cooling, world_dir: &std::path::Path) {
    let Ok(bytes) = std::fs::read(world_dir.join(FILE)) else { return };
    match decode_all(&bytes) {
        Ok((saved, cells)) => {
            *ledger = saved;
            *cooling = cells;
        }
        Err(e) => eprintln!("[failure-ledger] ignored invalid {FILE}: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conserves_input() {
        let rows = parse_ledger(include_str!("../../../../../../assets/failure_ledger.ron")).unwrap();
        let row = row_for(&rows, "kinetic").unwrap();
        for input in [0, 1, 999, 5000] {
            let out = ledger_step(row, input);
            assert_eq!(out.delivered + out.lost, input);
        }
    }
}
