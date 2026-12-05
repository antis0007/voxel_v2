//! Pure-data factory definitions split out of the application crate.

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
pub enum GearVision {
    Thermal,
    Radiation,
    Mana,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
pub enum GearSlot {
    Head,
    Chest,
    Legs,
    Feet,
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct GearDef {
    pub name: String,
    #[serde(default)]
    pub vision: Option<GearVision>,
    pub slot: GearSlot,
    #[serde(default)]
    pub rad_protect_pct: u8,
}

/// Provisional item counts per storage disk tier (1k/4k/16k/64k); still to be checked against the source.
pub const STORAGE_DISK_CAPACITIES: [u32; 4] = [1024, 4096, 16384, 65536];
pub const DISK_DRIVE_SLOTS: usize = 8;

/// Total item capacity of a drive: sums the tier of each occupied slot (unknown tiers count 0).
pub fn disk_drive_capacity(slots: &[Option<u8>; DISK_DRIVE_SLOTS]) -> u64 {
    slots
        .iter()
        .flatten()
        .filter_map(|&t| STORAGE_DISK_CAPACITIES.get(t as usize))
        .map(|&c| u64::from(c))
        .sum()
}

pub const GEAR_RON: &str = include_str!("../../../assets/factory_gear.ron");

/// Parses the gear table; a malformed file yields an empty table.
pub fn parse_gear(src: &str) -> Vec<GearDef> {
    ron::from_str(src).unwrap_or_default()
}

/// Radiation protection percent (0-100) of a named gear item in `gear`.
pub fn gear_rad_protect_in(gear: &[GearDef], name: &str) -> u8 {
    gear.iter().find(|g| g.name == name).map_or(0, |g| g.rad_protect_pct.min(100))
}

/// Vision granted by a named gear item in `gear`, if any.
pub fn gear_vision_in(gear: &[GearDef], name: &str) -> Option<GearVision> {
    gear.iter().find(|g| g.name == name).and_then(|g| g.vision)
}

/// One fixed step of dose: adds `r` reduced by total `protect` percent (capped 100).
pub fn dose_step(dose: u32, r: u8, protect: u8) -> u32 {
    let p = u32::from(protect.min(100));
    dose.saturating_add(u32::from(r) * (100 - p) / 100)
}
