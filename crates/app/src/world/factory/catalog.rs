//! Stable machine identities and authored machine definitions. Simulation and
//! persistence consume this catalogue through the factory facade; machine data
//! remains in assets/machines.ron.
use super::{B, power};

// One declaration owns the enum, its iteration order and its current count.
// IDs are persisted in saves and used as kit-array indices. Append new kinds;
// never renumber an existing kind or reuse its ID.
macro_rules! machine_kinds {
    ($($kind:ident = $id:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
        #[repr(u32)]
        pub enum Kind {
            $($kind = $id),+
        }
        impl Kind {
            pub const ALL: [Self; Self::COUNT] = [$(Self::$kind),+];
            pub const COUNT: usize = [$(Self::$kind),+].len();
        }
    };
}

machine_kinds! {
    Generator = 0,
    Crusher = 1,
    Furnace = 2,
    Feeder = 3,
    Storage = 4,
    Pipe = 5,
    Cable = 6,
    Bioreactor = 7,
    AlloyKiln = 8,
    Fabricator = 9,
    Cultivator = 10,
    MiningDrill = 11,
    Pump = 12,
    FluidPipe = 13,
    Tank = 14,
    Washer = 15,
    Battery = 16,
    CokeOven = 17,
    BlastFurnace = 18,
    CokeBrick = 19,
    BlastBrick = 20,
    InductionCasing = 21,
    InductionPort = 22,
    InductionCell = 23,
    InductionProvider = 24,
    Transformer = 25,
    Assembler = 26,
    SearedBrick = 27,
    SmelteryController = 28,
    SmelteryDrain = 29,
    SmelteryFaucet = 30,
    CastingTable = 31,
    CastingBasin = 32,
    ExhaustDuct = 33,
    Chimney = 34,
    DustFilter = 35,
    WetScrubber = 36,
    GasTank = 37,
    GasGenerator = 38,
    Quarry = 39,
    TransmissionTower = 40,
    SteelTransmissionTower = 41,
    ResonantTransmissionTower = 42,
    ServiceTransformer = 43,
    ServiceMeter = 44,
}

// Binary decoding indexes ALL with a saved ID. Catch gaps and reordering at
// compile time instead of silently loading a different machine.
const _: () = {
    let mut id = 0;
    while id < Kind::COUNT {
        assert!(
            Kind::ALL[id] as usize == id,
            "machine IDs must match catalogue order"
        );
        id += 1;
    }
};

impl Kind {
    /// Kinds that existed before save version 20.
    pub const LEGACY_COUNT: usize = 16;
    fn def(self) -> &'static MachineDef {
        let i = self as usize;
        live_table().get(i).unwrap_or_else(|| &MACHINES[i])
    }
    pub fn block(self) -> B {
        self.def().block
    }
    pub fn from_block(b: B) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.block() == b)
    }
    pub fn name(self) -> &'static str {
        self.def().name
    }
    /// Workbench cost in resource units (index, count).
    pub fn recipe(self) -> &'static [(usize, u32)] {
        &self.def().recipe
    }
    pub fn components(self) -> &'static [(Kind, u32)] {
        &self.def().components
    }
    pub fn yield_count(self) -> u32 {
        self.def().yield_count
    }
    pub fn accepts(self, i: usize) -> bool {
        self.def().accepts.contains(&i)
    }
    /// Multiblock casing. Not a port, not a machine: it only gives shape to a
    /// coke oven or blast furnace.
    pub fn structural(self) -> bool {
        self.def().structural
    }
    /// Holds grid energy in a pool: batteries, transformers, matrix ports.
    pub fn stores_power(self) -> bool {
        self.def().stores_power
    }
    pub fn conduit(self) -> bool {
        self.def().conduit
    }
    pub fn powered(self) -> bool {
        self.def().powered
    }
    pub fn excavates(self) -> bool {
        matches!(self, Self::MiningDrill | Self::Quarry)
    }
    pub fn tower_tier(self) -> Option<u32> {
        match self {
            Self::TransmissionTower => Some(0),
            Self::SteelTransmissionTower => Some(1),
            Self::ResonantTransmissionTower => Some(2),
            _ => None,
        }
    }
    /// Machines that take the three-step upgrade: drives for consumers,
    /// cell chemistry for batteries.
    pub fn upgradable(self) -> bool {
        self.def().upgradable
    }

    pub(super) fn max_upgrade(self) -> u32 {
        if self == Self::Battery {
            power::MITHRIL_TIER
        } else if self == Self::Storage {
            super::bin::MAX_TIER
        } else if self == Self::GasGenerator {
            3
        } else {
            2
        }
    }
    /// Cost of the first upgrade, then of every later one.
    pub fn upgrade_cost(self, level: u32) -> &'static [(usize, u32)] {
        &self.def().upgrade_cost[usize::from(level != 0)]
    }
    pub fn water_port(self) -> bool {
        self.def().water_port
    }
    pub(crate) fn generator(self) -> bool {
        self.def().generator
    }
}

/// One machine kind's data row, from `assets/machines.ron`; indexed by `Kind as usize`.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MachineDef {
    pub kind: Kind,
    pub block: B,
    #[serde(deserialize_with = "leak")]
    pub name: &'static str,
    pub recipe: Vec<(usize, u32)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<(Kind, u32)>,
    pub yield_count: u32,
    /// Resource indices the machine takes as input.
    pub accepts: Vec<usize>,
    pub structural: bool,
    pub stores_power: bool,
    pub conduit: bool,
    pub powered: bool,
    pub upgradable: bool,
    /// Cost of upgrade level 0, then of every later level.
    pub upgrade_cost: [Vec<(usize, u32)>; 2],
    pub water_port: bool,
    pub generator: bool,
}

const MACHINES_RON: &str = include_str!("../../../../../assets/machines.ron");
/// The machine table built at launch; [`Kind`] lookups read the live table, which starts as this.
pub static MACHINES: std::sync::LazyLock<Vec<MachineDef>> = std::sync::LazyLock::new(|| {
    parse_machines(MACHINES_RON).unwrap_or_else(|error| panic!("assets/machines.ron: {error}"))
});

/// Parses and checks a whole machine table: every Kind once, in enum order.
fn parse_machines(text: &'static str) -> Result<Vec<MachineDef>, String> {
    let rows: Vec<MachineDef> = ron::from_str(text).map_err(|e| e.to_string())?;
    if rows.len() != Kind::COUNT {
        return Err(format!(
            "must list every Kind once, in enum order: {} rows, expected {}",
            rows.len(),
            Kind::COUNT
        ));
    }
    for (i, row) in rows.iter().enumerate() {
        if row.kind as usize != i {
            return Err(format!("row {i} is {:?}, expected enum order", row.kind));
        }
    }
    Ok(rows)
}

fn store() -> &'static std::sync::RwLock<&'static [MachineDef]> {
    static STORE: std::sync::OnceLock<std::sync::RwLock<&'static [MachineDef]>> = std::sync::OnceLock::new();
    STORE.get_or_init(|| std::sync::RwLock::new(MACHINES.as_slice()))
}

fn live_table() -> &'static [MachineDef] {
    match store().read() {
        Ok(guard) => *guard,
        Err(poisoned) => *poisoned.into_inner(),
    }
}

fn swap_table(table: &'static [MachineDef]) {
    match store().write() {
        Ok(mut guard) => *guard = table,
        Err(poisoned) => *poisoned.into_inner() = table,
    }
}

/// The live machine row for a kind (the launch row until a development reload swaps it).
pub fn live_def(kind: Kind) -> &'static MachineDef {
    kind.def()
}

/// The whole live machine table; capture it before a reload to diff with [`changed_rows`].
pub fn live_rows() -> &'static [MachineDef] {
    live_table()
}

/// Kinds whose row differs between `before` and the live table (development reload report).
pub fn changed_rows(before: &[MachineDef]) -> Vec<String> {
    let live = live_table();
    Kind::ALL
        .iter()
        .enumerate()
        .filter(|&(i, _)| before.get(i) != live.get(i))
        .map(|(_, k)| format!("{k:?}"))
        .collect()
}

/// File a machine table reload reads under the asset directory.
pub const RELOAD_FILE: &str = "machines.ron";
/// Most development swaps per launch; bounds the tables leaked by reloads.
pub const RELOAD_CAP: u32 = 64;
static RELOADS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static UNCHANGED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static LIVE_HASH: std::sync::LazyLock<std::sync::atomic::AtomicU64> =
    std::sync::LazyLock::new(|| std::sync::atomic::AtomicU64::new(text_hash(MACHINES_RON)));

/// FNV-1a over the source text; only compares reload inputs, never saved.
fn text_hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// Successful development reloads since launch.
pub fn reloads() -> u32 {
    RELOADS.load(std::sync::atomic::Ordering::Relaxed)
}
/// Reloads skipped because the file matched the live table.
pub fn unchanged_reloads() -> u32 {
    UNCHANGED.load(std::sync::atomic::Ordering::Relaxed)
}
/// Most parse attempts per launch (each leaks its text, at most 4 MiB).
pub const ATTEMPT_CAP: u32 = 2 * RELOAD_CAP;
static ATTEMPTS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Parse attempts (good or bad) since launch; capped at [`ATTEMPT_CAP`].
pub fn attempts() -> u32 {
    ATTEMPTS.load(std::sync::atomic::Ordering::Relaxed)
}
/// True while the live table is the one built at launch.
pub fn built_in_live() -> bool {
    LIVE_HASH.load(std::sync::atomic::Ordering::Relaxed) == text_hash(MACHINES_RON)
}

/// Development reload: parse and check `dir/machines.ron` whole, then swap.
/// The table must keep every Kind in order, so no placed machine loses its row.
/// Any error keeps the current table. `Ok(false)` = unchanged text, no swap.
/// Call between fixed steps on the thread that steps the factory.
pub fn reload_from(dir: &std::path::Path) -> Result<bool, String> {
    let path = dir.join(RELOAD_FILE);
    let size = std::fs::metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?.len();
    if size > 4 * 1024 * 1024 {
        return Err(format!("{}: larger than 4 MiB", path.display()));
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    if text.len() > 4 * 1024 * 1024 {
        return Err(format!("{}: larger than 4 MiB", path.display()));
    }
    let hash = text_hash(&text);
    if hash == LIVE_HASH.load(std::sync::atomic::Ordering::Relaxed) {
        UNCHANGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return Ok(false);
    }
    if reloads() >= RELOAD_CAP {
        return Err(format!("reload limit of {RELOAD_CAP} reached; restart to reload again"));
    }
    // The row type borrows for 'static; every parse attempt (good or bad) leaks its text,
    // so attempts share a cap of ATTEMPT_CAP x 4 MiB.
    if ATTEMPTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= ATTEMPT_CAP {
        ATTEMPTS.store(ATTEMPT_CAP, std::sync::atomic::Ordering::Relaxed);
        return Err(format!("parse attempt limit of {ATTEMPT_CAP} reached; restart to reload again"));
    }
    let text: &'static str = Box::leak(text.into_boxed_str());
    let table = parse_machines(text).map_err(|e| format!("{}: {e}", path.display()))?;
    // Resource indices feed array lookups in the factory tick: refuse any past the resource table.
    if let Some((kind, field, index)) = out_of_range_resource(&table) {
        return Err(format!(
            "{}: {kind:?} {field} names resource {index}; only {} resources exist",
            path.display(),
            super::RESOURCE_COUNT
        ));
    }
    // Placed machines are stored as their block: a reload may retune a row but never move its block.
    let live = live_table();
    for (row, old) in table.iter().zip(live.iter()) {
        if row.block != old.block {
            return Err(format!("{}: {:?} changes its block; placed machines would lose their row", path.display(), row.kind));
        }
    }
    // Comment or whitespace edits parse to the live rows: report unchanged and keep the reload cap.
    // The hash stays, so `built_in_live` still means the launch rows.
    if table.as_slice() == live {
        UNCHANGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return Ok(false);
    }
    swap_table(Box::leak(table.into_boxed_slice()));
    LIVE_HASH.store(hash, std::sync::atomic::Ordering::Relaxed);
    RELOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Ok(true)
}

/// First resource index in `recipe`, `accepts` or `upgrade_cost` at or past the resource table.
fn out_of_range_resource(table: &[MachineDef]) -> Option<(Kind, &'static str, usize)> {
    let bad = |i: usize| i >= super::RESOURCE_COUNT;
    table.iter().find_map(|row| {
        if let Some(&(i, _)) = row.recipe.iter().find(|&&(i, _)| bad(i)) {
            return Some((row.kind, "recipe", i));
        }
        if let Some(&i) = row.accepts.iter().find(|&&i| bad(i)) {
            return Some((row.kind, "accepts", i));
        }
        row.upgrade_cost
            .iter()
            .flatten()
            .find(|&&(i, _)| bad(i))
            .map(|&(i, _)| (row.kind, "upgrade_cost", i))
    })
}

static REVERTS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Reverts to the launch table since launch.
pub fn reverts() -> u32 {
    REVERTS.load(std::sync::atomic::Ordering::Relaxed)
}
/// Put the launch table back (no file read, nothing leaked, not capped).
/// Returns false when the launch table is already live.
pub fn revert_to_embedded() -> bool {
    if built_in_live() {
        return false;
    }
    swap_table(MACHINES.as_slice());
    LIVE_HASH.store(text_hash(MACHINES_RON), std::sync::atomic::Ordering::Relaxed);
    REVERTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    true
}

pub use engine_content::factory_defs::{dose_step, GearDef, GearSlot, GearVision};

/// Radiation protection percent (0-100) of a named gear item.
pub fn gear_rad_protect(name: &str) -> u8 {
    engine_content::factory_defs::gear_rad_protect_in(&GEAR, name)
}


pub static GEAR: std::sync::LazyLock<Vec<GearDef>> = std::sync::LazyLock::new(|| {
    engine_content::factory_defs::parse_gear(engine_content::factory_defs::GEAR_RON)
});

/// Vision granted by an equipped gear item name, if any.
pub fn gear_vision(name: &str) -> Option<GearVision> {
    engine_content::factory_defs::gear_vision_in(&GEAR, name)
}

pub use engine_content::factory_defs::{
    disk_drive_capacity, DISK_DRIVE_SLOTS, STORAGE_DISK_CAPACITIES,
};

fn leak<'de,D: serde::Deserializer<'de>>(d: D) -> Result<&'static str, D::Error> {
    <String as serde::Deserialize>::deserialize(d).map(|s| &*Box::leak(s.into_boxed_str()))
}

#[cfg(test)]
mod tests;
