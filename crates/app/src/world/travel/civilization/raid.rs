//! Raider band table and pure day-resolved outcome. Seeded, no wall-clock.
use serde::Deserialize;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
pub(crate) enum RaidTarget { GuardTower, Barracks, Any }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RaidOutcome { Repelled, Retreated, Breached }

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct RaidBandDef {
    pub id: String,
    pub incident: String,
    pub size_min: u32,
    pub size_max: u32,
    pub approach_days: u32,
    pub retreat_morale: f32,
    pub target: RaidTarget,
    pub loot_food: i32,
    pub standing_cost: i32,
    pub warn_days: u32,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct RaidBands {
    pub rows: Vec<RaidBandDef>,
    /// Off by default: the daily per-site raid pass does not run.
    #[serde(default)] pub raids_enabled: bool,
    #[serde(default = "repelled_default")] pub repelled_delta: i16,
    #[serde(default = "retreated_default")] pub retreated_delta: i16,
    #[serde(default = "breached_default")] pub breached_delta: i16,
    /// Off by default: a breach costs the flat `breached_delta`. On, it costs the
    /// band row's own `standing_cost` (clamped to the i16 range) instead.
    #[serde(default)] pub band_breach_cost: bool,
}

fn repelled_default() -> i16 { 4 }
fn retreated_default() -> i16 { 1 }
fn breached_default() -> i16 { -6 }

impl Default for RaidBands {
    fn default() -> Self {
        Self { rows: Vec::new(), raids_enabled: false, repelled_delta: repelled_default(),
            retreated_delta: retreated_default(), breached_delta: breached_default(), band_breach_cost: false }
    }
}

static BANDS: LazyLock<RaidBands> = LazyLock::new(|| {
    ron::from_str(include_str!("../../../../../../assets/raid_bands.ron")).unwrap_or_else(|error| {
        eprintln!("raid_bands.ron invalid: {error}");
        RaidBands::default()
    })
});

pub(crate) fn bands() -> &'static RaidBands { &BANDS }

/// One raid per site below the player charter: a seeded band row is resolved
/// against the site's defence and the outcome moves its standing. Returns
/// (repelled, retreated, breached) counts plus the (site, food taken) of each
/// breach (full loot) or retreat (half loot); does nothing unless the asset flag or the world's `daily_raids`
/// system (`world_on`) enables it.
pub(crate) fn run_day(politics: &mut super::politics::State, seed: u64, day: u32, world_on: bool,
    defence_of: impl Fn(u8) -> Option<f32>) -> Option<((u32, u32, u32), Vec<(u8, i32)>)> {
    let table = bands();
    if !(table.raids_enabled || world_on) || table.rows.is_empty() { return None; }
    let mut counts = (0u32, 0u32, 0u32);
    let mut loot = Vec::new();
    let mut breach_lines = 0u32;
    let mut trade_lines = 0u32;
    let mut warn_lines = 0u32;
    for site in 0..super::PLAYER_CHARTER {
        let Some(defence) = defence_of(site) else { continue };
        let site_seed = seed ^ u64::from(site).wrapping_mul(0xD6E8_FEB8_6659_FD93);
        let Some(def) = band_for(site_seed, day, &table.rows) else { continue };
        let breaches_before = counts.2;
        let delta = match resolve(site_seed, day, defence, def) {
            RaidOutcome::Repelled => { counts.0 += 1; table.repelled_delta }
            RaidOutcome::Retreated => {
                // A band driven off still carries away half its loot, as in the incident raid path.
                counts.1 += 1;
                if def.loot_food / 2 > 0 { loot.push((site, def.loot_food / 2)); }
                table.retreated_delta
            }
            RaidOutcome::Breached => {
                counts.2 += 1;
                if def.loot_food > 0 { loot.push((site, def.loot_food)); }
                breach_delta(table, def)
            }
        };
        let closed_before = politics.trade_closed(site);
        politics.standing_event(site, delta);
        // A raid that closes or reopens a site's trade page gets its own line, at most four per day.
        let closed_after = politics.trade_closed(site);
        if closed_before != closed_after && trade_lines < 4 {
            trade_lines += 1;
            let what = if closed_after { "closed" } else { "reopened" };
            politics.raid_note(format!("Day {day}: site {site} trade {what} after raids, standing {}", politics.standing_of(site)));
        }
        // Breaches get their own log line (band and resulting standing), at most four per day.
        if counts.2 > breaches_before && breach_lines < 4 {
            breach_lines += 1;
            let standing = politics.standing_of(site);
            politics.raid_note(format!("Day {day}: site {site} broken by {}, standing {standing}", def.id));
        }
        // Advance warning: the seeded raid due in `warn_days` would break today's defence.
        if let Some((ahead, band)) = warning(site_seed, day, defence, &table.rows) {
            if warn_lines < 4 {
                warn_lines += 1;
                politics.raid_note(format!("Day {day}: site {site} warned of a raid of {band} in {ahead} days, defence {defence:.0}"));
            }
        }
    }
    Some((counts, loot))
}

/// Standing change of a breach: the flat table delta, or the band's own cost when enabled.
fn breach_delta(table: &RaidBands, def: &RaidBandDef) -> i16 {
    if !table.band_breach_cost { return table.breached_delta; }
    def.standing_cost.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
}

/// Band row a site faces on a given day (same seeded pick as `run_day`).
fn band_for<'a>(site_seed: u64, day: u32, rows: &'a [RaidBandDef]) -> Option<&'a RaidBandDef> {
    if rows.is_empty() { return None; }
    let h = (site_seed ^ u64::from(day)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    rows.get(((h >> 33) as usize) % rows.len())
}

/// When the band due `warn_days` ahead would break the given defence, returns
/// (days ahead, band size). `warn_days` 0 means no warning.
fn warning(site_seed: u64, day: u32, defence: f32, rows: &[RaidBandDef]) -> Option<(u32, u32)> {
    let today = band_for(site_seed, day, rows)?;
    let ahead = today.warn_days;
    if ahead == 0 { return None; }
    let due = day.checked_add(ahead)?;
    let def = band_for(site_seed, due, rows)?;
    (resolve(site_seed, due, defence, def) == RaidOutcome::Breached).then(|| (ahead, band_size(site_seed, due, def)))
}

/// Band size for a seeded day.
pub(crate) fn band_size(seed: u64, day: u32, def: &RaidBandDef) -> u32 {
    let h = (seed ^ u64::from(day).wrapping_mul(0x9E37_79B9_7F4A_7C15)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let span = def.size_max.saturating_sub(def.size_min) + 1;
    def.size_min + ((h >> 32) as u32) % span
}

/// Defence is guard count plus a bonus when a tower or barracks stands.
pub(crate) fn resolve(seed: u64, day: u32, defence: f32, def: &RaidBandDef) -> RaidOutcome {
    let band = band_size(seed, day, def) as f32;
    if defence >= band { RaidOutcome::Repelled }
    else if defence >= band * def.retreat_morale { RaidOutcome::Retreated }
    else { RaidOutcome::Breached }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolves() {
        let d = &bands().rows[0];
        assert_eq!(resolve(1, 2, 99.0, d), RaidOutcome::Repelled);
        assert_eq!(resolve(1, 2, 0.0, d), RaidOutcome::Breached);
        assert_eq!(band_size(1, 2, d), band_size(1, 2, d));
    }
}
