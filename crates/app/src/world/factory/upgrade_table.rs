//! Drive upgrade effects read from `assets/upgrades.ron` (parity A03-08).
fn hundred() -> u32 { 100 }

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    tier: u32,
    byproduct_pct: u32,
    #[serde(default = "hundred")]
    speed_pct: u32,
    #[serde(default = "hundred")]
    power_pct: u32,
}

static TABLE: std::sync::LazyLock<Vec<(u32, u32, u32, u32)>> = std::sync::LazyLock::new(|| {
    ron::from_str::<Vec<Row>>(include_str!("../../../../../assets/upgrades.ron")).unwrap_or_default()
        .into_iter().map(|row| (row.tier, row.byproduct_pct, row.speed_pct, row.power_pct)).collect()
});

/// Byproduct scale in percent for a drive tier; 100 when unlisted.
pub(crate) fn byproduct_pct(tier: u32) -> u32 {
    TABLE.iter().find(|r| r.0 == tier).map_or(100, |r| r.1)
}

/// Speed scale in percent for a drive tier; 100 when unlisted.
pub(crate) fn speed_pct(tier: u32) -> u32 {
    TABLE.iter().find(|r| r.0 == tier).map_or(100, |r| r.2)
}

/// Power draw scale in percent for a drive tier; 100 when unlisted.
pub(crate) fn power_pct(tier: u32) -> u32 {
    TABLE.iter().find(|r| r.0 == tier).map_or(100, |r| r.3)
}

/// `(byproduct_pct, speed_pct, power_pct)` for a drive tier; 100 when unlisted.
pub(crate) fn report(tier: u32) -> (u32, u32, u32) {
    TABLE.iter().find(|r| r.0 == tier).map_or((100, 100, 100), |r| (r.1, r.2, r.3))
}

/// Byproduct amount after the tier scale, rounded down, at least 1.
pub(crate) fn scale_byproduct(amount: u32, tier: u32) -> u32 {
    (amount * byproduct_pct(tier) / 100).max(1)
}

/// Batch length in factory ticks after the tier speed scale, rounded up, at least 1.
pub(crate) fn scale_ticks(ticks: u32, tier: u32) -> u32 {
    ticks.saturating_mul(100).div_ceil(speed_pct(tier).max(1)).max(1)
}

/// Power draw per factory tick after the tier power scale, rounded down.
pub(crate) fn scale_power(power: u32, tier: u32) -> u32 {
    power.saturating_mul(power_pct(tier)) / 100
}
