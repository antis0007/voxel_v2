//! Metre-grid factory assemblies. Item and power networks are separate, bounded,
//! deterministic graphs; only conduits carry traffic between machine ports.
use super::{BlockId as B, World, mark_chunk_and_neighbors_dirty};
use super::industry::SPECIES;
use glam::{IVec3, Vec3};
use std::collections::{HashMap, HashSet, VecDeque};
/// Pile moderation from water held in a neighbouring machine: 64+ gives 2, 8+ gives 1.
pub fn moderator_weight(water: u32) -> u32 {
    if water >= 64 { 2 } else if water >= 8 { 1 } else { 0 }
}
#[allow(dead_code)]
pub(crate) mod autocraft;
pub(crate) mod guide;
#[allow(dead_code)]
pub(crate) mod transmute;
pub(crate) mod extraction;
mod riders;
#[allow(dead_code)]
mod crusher_rig;
pub mod field_emitter;
mod persistence;
#[cfg(all(test, feature = "multiplayer"))]
mod network_tests;
pub mod catalog;
pub(crate) mod chest_io;
pub mod industry;
pub mod isotope;
pub mod nuclear;
pub mod blocks;
pub mod micro_parts;
pub mod biomatter;
pub mod sap;
pub mod emp;
pub(crate) mod forcefield;
pub mod ritual;
#[allow(dead_code)]
pub(crate) mod turret;
pub mod petroleum;
pub mod chips;
pub mod assembler;
pub mod drone;
pub mod turtle;
pub mod induction;
pub mod element_ledger;
pub mod multiblock;
pub mod bases;
pub mod overview;
pub mod fuel_order;
pub mod stock_order;
pub mod pile;
pub mod mixer;
pub mod power;
mod power_trace;
mod thermal;
pub mod keep_awake;
pub mod portable;
pub mod quarry;
pub mod transmission;
pub mod vm;
pub mod signal;
pub mod residential;
pub mod placer;
pub mod deployer;
mod quick_stack;
pub mod sides;
pub mod ports;
pub mod script;
#[allow(dead_code)]
pub mod pulse;
pub mod stats;
pub mod recipes;
mod process_table;
pub(crate) mod upgrade_table;
pub mod transit;
pub mod train;
mod routes;
#[cfg(test)]
mod packing_tests;
#[cfg(test)]
mod authority_tests;
#[cfg(test)]
mod block_tests;
#[cfg(test)]
mod routing_reference;
#[cfg(test)]
mod routing_tests;
pub(crate) use extraction::tick_world;

// Keep the factory API stable while the catalogue owns machine definitions.
#[allow(unused_imports)]
pub use catalog::{Kind, MachineDef, MACHINES, gear_rad_protect, gear_vision};
pub use power::display_status;
pub use engine_content::factory_resources::RESOURCE_COUNT;
pub const COKE: usize = 19;
pub const CREOSOTE: usize = 20;
pub const ETHANOL: usize = 21;
pub const GOLD_CONCENTRATE: usize = 22;
pub const GOLD_INGOT: usize = 23;
pub const FEATHERS: usize = 24;
pub const CHARCOAL: usize = 25;
pub const CORDWOOD: usize = 26;
pub use persistence::{FACTORY_FORMAT, LEGACY_RESOURCE_COUNT, resources_in_save};
#[cfg(feature = "multiplayer")]
use persistence::{read_counts, read_gas_counts};
#[cfg(feature = "multiplayer")]
pub(crate) use persistence::{read_resources, write_resources};
pub use engine_content::fabrication::CAPACITY;
pub(crate) mod bin;
pub(crate) mod bin_network;
pub(crate) mod mana_net;
const TICK_SECONDS: f32 = 1.0 / engine_content::fabrication::TICKS_PER_SECOND as f32;

#[derive(serde::Deserialize)]
struct FactoryTick {
    catch_up_steps: u32,
}

/// Fixed factory steps allowed per frame; loaded once, 1 keeps one step per frame.
fn catch_up_steps() -> u32 {
    static STEPS: std::sync::LazyLock<u32> = std::sync::LazyLock::new(|| {
        match ron::from_str::<FactoryTick>(include_str!("../../../../assets/factory_tick.ron")) {
            Ok(t) => t.catch_up_steps.clamp(1, 8),
            Err(error) => {
                eprintln!("factory_tick.ron unreadable: {error}");
                1
            }
        }
    });
    *STEPS
}
pub const MAX_MACHINERY: usize = 4096;
/// Casing and machinery share coordinates, but casings do not add network ports.
pub const MAX_ASSEMBLIES: usize = 8192;
pub(crate) const DIRS: [IVec3; 6] = [
    IVec3::X,
    IVec3::NEG_X,
    IVec3::Y,
    IVec3::NEG_Y,
    IVec3::Z,
    IVec3::NEG_Z,
];

#[derive(Clone)]
#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
pub struct Node {
    pub kind: Kind,
    /// Derived from the chip bay's saved production order; not serialized here.
    pub lab_recipe: Option<u8>,
    #[cfg_attr(feature = "multiplayer", serde(serialize_with = "write_resources", deserialize_with = "read_resources"))]
    pub input: [u32; RESOURCE_COUNT],
    #[cfg_attr(feature = "multiplayer", serde(serialize_with = "write_resources", deserialize_with = "read_resources"))]
    pub output: [u32; RESOURCE_COUNT],
    /// Saved from format 11. Whole blocks use item counts, not resource units.
    pub blocks: blocks::Buffers,
    /// Whole stackable items held in Bin mode.
    #[cfg_attr(feature = "multiplayer", serde(default, skip_serializing_if = "Option::is_none"))]
    pub bin_stock: Option<super::inventory::ItemStack>,
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub placer: placer::Buffer,
    pub energy: u32,
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub service_energy: u64,
    /// Chemical tank in a chemical mode: stored infusion, pigment or slurry.
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub chemical: u32,
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub service_delivered: u32,
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub service_requested: u32,
    /// Power bridge totals in units: intake, delivered, loss. Not saved.
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub bridge: [u64; 3],
    pub burn: u32,
    pub progress: u32,
    pub recipe: Option<usize>,
    pub enabled: bool,
#[cfg_attr(feature="multiplayer", serde(deserialize_with="crate::multiplayer::text::string"))]
    pub status: crate::world::interaction::Text,
    pub mode: u32,
    pub upgrade: u32,
    pub filter: Option<usize>,
    pub phase: f32,
    pub activity: f32,
    pub water: u32,      // 512 units per cubic metre at every voxel scale
    pub excavation: u32, // next cell in the drill shaft
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub quarry: quarry::Settings,
    pub(super) work_clock: f32,
    pub draining: bool,
    /// Signed power flow last tick in units (= kW): positive while a
    /// generator produces or a battery charges, negative while drawing.
    pub flow: i32,
    /// Signed kW across each cable face during the last distribution tick.
    #[cfg_attr(feature = "multiplayer", serde(default, skip_serializing_if = "Option::is_none"))]
    pub cable_trace: Option<[i16; 6]>,
    /// Multiblock controllers and bricks: part of a complete shell.
    pub formed: bool,
    /// Controllers: (bricks found, bricks needed) for the best orientation.
    pub structure: (u16, u16),
    /// Controllers: outward face of the oven door / tuyere or direction of the quarry pit.
    pub facing: IVec3,
    /// Saved from format 10. Assembler: recipe index + 1 (0 = none).
    /// Battery: I/O limit in kW (0 = the cell's full rate).
    /// Mining drill or quarry: depth in metres (0 = 24 m).
    /// Supported processors: tagged stock reserve, or legacy fuel batch.
    pub target: u32,
    /// Saved from format 10. Assembler: finished items that are not
    /// resources (machine kits), waiting to be collected.
    pub stock: u32,
    /// Induction ports: the port that holds the formed matrix's energy.
    pub pool: Option<IVec3>,
    /// Induction matrix master: capacity (units) and transfer rate (units per tick).
    pub store_cap: u32,
    pub store_rate: u32,
    /// Item face roles, two bits per `DIRS` entry: 0 both, 1 in, 2 out, 3 off.
    /// Factory format 13. Conduits stay 0; closed conduit faces stay in `target`.
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub faces: u32,
    #[cfg_attr(feature = "multiplayer", serde(default, deserialize_with = "read_gas_counts"))]
    pub exhaust: [u32; SPECIES],
    #[cfg_attr(feature = "multiplayer", serde(default, deserialize_with = "read_gas_counts"))]
    pub residue: [u32; SPECIES],
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub filter_credit: u32,
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub gas_vent: bool,
    #[cfg_attr(feature = "multiplayer", serde(default = "industry::default_fuel"))]
    pub fuel_resource: u32,
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub ruptured: bool,
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub gas_vent_side: u8,
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub gas_vent_species: u8,
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub separator_water_mg: u32,
    /// Painted facade block (factory format 27). Appearance only: the
    /// machine's kind, buffers and behaviour are unchanged.
    #[cfg_attr(feature = "multiplayer", serde(default, skip_serializing_if = "Option::is_none"))]
    pub skin: Option<B>,
    /// Generator ports (MP20-02): bit 0 intake, bit 1 output, bit 2 monitor.
    /// 0 = legacy, every face works. Not yet saved to disk.
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub ports: u8,
}
impl Node {
    /// True when a generator with configured ports lacks intake or output.
    pub fn ports_suspended(&self) -> bool {
        self.ports != 0 && self.ports & 0b011 != 0b011
    }
    pub(crate) fn new(kind: Kind) -> Self {
        Self {
            kind,
            lab_recipe: None,
            input: [0; RESOURCE_COUNT],
            output: [0; RESOURCE_COUNT],
            blocks: blocks::Buffers::default(),
            bin_stock: None,
            placer: placer::Buffer::default(),
            energy: 0,
            service_energy: 0,
            chemical: 0,
            service_delivered: 0,
            service_requested: 0,
            bridge: [0; 3],
            burn: 0,
            progress: 0,
            recipe: None,
            enabled: kind != Kind::Quarry,
            status: "Ready",
            mode: if matches!(kind, Kind::Storage | Kind::Quarry) { 1 } else { 0 },
            upgrade: 0,
            filter: None,
            phase: 0.0,
            activity: 0.0,
            water: 0,
            excavation: 0,
            quarry: quarry::Settings::default(),
            work_clock: 0.0,
            draining: false,
            flow: 0,
            cable_trace: None,
            formed: false,
            structure: (0, 0),
            facing: IVec3::NEG_Z,
            target: 0,
            stock: 0,
            pool: None,
            store_cap: 0,
            store_rate: 0,
            faces: 0,
            exhaust: [0; SPECIES],
            residue: [0; SPECIES],
            filter_credit: 0,
            gas_vent: false,
            fuel_resource: industry::default_fuel(),
            ruptured: false,
            gas_vent_side: 0,
            gas_vent_species: 0,
            separator_water_mg: 0,
            skin: None,
            ports: 0,
        }
    }
}

/// A block usable as a painted facade: opaque, solid and not itself a machine.
pub fn paintable(b: B) -> bool {
    b.is_solid() && b.is_opaque() && Kind::from_block(b).is_none()
}

/// Fixed-size counts; serde/default implementations also support more than 32 kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KindCounts(pub [u32; Kind::COUNT]);
impl Default for KindCounts { fn default()->Self {Self([0;Kind::COUNT])} }
impl std::ops::Deref for KindCounts {type Target=[u32;Kind::COUNT];fn deref(&self)->&Self::Target{&self.0}}
impl std::ops::DerefMut for KindCounts {fn deref_mut(&mut self)->&mut Self::Target{&mut self.0}}
#[derive(Default)]
#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
pub struct Factory {
    /// Running signal display while the `signal_network` system is on (not saved).
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub(crate) signal_display: Option<signal::DisplayRun>,
    /// Observer watching the machine count while `signal_network` is on (not saved).
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub(crate) pulse_observer: pulse::Observer,
    /// Observer pulses seen so far (not saved).
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub(crate) pulse_edges: u32,
    /// Active autocraft job (saved from factory format 30).
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub(crate) autocraft: Option<autocraft::Job>,
    /// How the last autocraft job ended (saved from factory format 31).
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub(crate) autocraft_last: Option<autocraft::Outcome>,
    /// Output of the last finished bin job: (stored in the bins, did not fit). Not saved.
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub(crate) autocraft_stored: Option<(u32, u32)>,
    /// Requests waiting behind the running autocraft job, oldest first. Not saved.
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub(crate) autocraft_waiting: Vec<autocraft::Waiting>,
    /// Tree taps beside a living tree, sampled each factory tick (not saved).
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    sap_trees: Vec<IVec3>,
    /// Solar-evaporation washers with enough light this tick, sorted (not saved).
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    sunlit_washers: Vec<IVec3>,
    /// Assemblers whose cell fails the cleanroom predicate this tick, sorted (not saved).
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    contaminated: Vec<IVec3>,
    /// Gas-tank cells for the tank passes of the current fixed step (not saved); see `tank_cells`.
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    tank_census: Option<std::sync::Arc<[IVec3]>>,
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    drill_delivery: bool,
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    furnace_ingot: bool,
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    waterwheel_turning: bool,
    /// Goal-event bits this shared factory has produced this session. Sent to
    /// guests so co-op production credit follows the host's authoritative tick;
    /// network-only (the binary save layout is unchanged).
    #[cfg_attr(feature = "multiplayer", serde(default, skip_serializing_if = "is_zero"))]
    pub(crate) milestones: u32,
    /// Consumed into the persistent workshop record after a real pipe delivery.
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub(crate) workshop_delivery: bool,
    pub nodes: crate::fast_hash::FastMap<IVec3, Node>,
    /// Second conduit layer sharing a cell with a primary conduit (not saved).
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub riders: crate::fast_hash::FastMap<IVec3, Node>,
    /// Crude drawn from each reservoir cell (factory format 28 tail). Host-only.
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub oil_drawn: std::collections::BTreeMap<(i32, i32), u32>,
    pub kits: KindCounts,
    /// Stable machine groups for dashboards; rebuilt from `nodes`, never saved.
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub bases: bases::Bases,
    pub focus: Option<IVec3>,
    pub bench: Option<IVec3>,
    accumulator: f32,
    topology: bool,
    power: Vec<Network>,
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    wire_terrain: transmission::Terrain,
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    wire_preview: std::cell::RefCell<transmission::PreviewCache>,
    items: Vec<Network>,
    fluids: Vec<Network>,
    cursor: usize,
    /// Piles that melted down since the world last collected them.
    meltdowns: Vec<IVec3>,
    /// Items currently travelling through item pipes.
    pub packets: Vec<transit::Packet>,
    /// Amount in flight toward each (machine, resource); counts against capacity.
    reserved: HashMap<(IVec3, usize), u32>,
    /// Items that lost their route (pipe or machine removed) and go back to the player.
    refunds: Vec<(usize, u32)>,
    /// Item pipe cell -> index into `items`.
    item_net: HashMap<IVec3, usize>,
    /// Live reserve destinations, derived on the factory clock and shown to guests.
    #[cfg_attr(feature = "multiplayer", serde(default, skip_serializing_if = "Vec::is_empty"))]
    stock_receivers: Vec<(IVec3, IVec3)>,
    /// Route trees for `items`; cleared whenever the networks are rebuilt.
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    routes: routes::Routes,
    /// Drill and pump positions, reused by every fixed step.
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    machine_scratch: Vec<IVec3>,
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    thermal_contacts: thermal::Contacts,
    /// Who sleeps and which keep-awake bank pays for far machines; rebuilt every step.
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub awake: keep_awake::State,
    /// Blast steel grades by its carbon and heat history (rules gate, set each step).
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub(crate) steel_grading: bool,
    /// Vis per chunk column (x, z); spreads slowly to face neighbours. Not saved yet.
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub vis_pool: std::collections::BTreeMap<(i32, i32), u32>,
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub(crate) vis_tick: u32,
    /// Warp-stone registry of the link network (warp_stones system). Not saved yet.
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub warps: transmission::WarpTable,
    /// Energy hatches feed adjacent machines (automation rules gate, set each step).
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub(crate) energy_hatches: bool,
    /// Mana fonts fire directed bursts (magic rules gate, set each step).
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub(crate) mana_bursts: bool,
    /// Last mana burst result for status readouts: (status, delivered, lost) of the latest tick.
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub(crate) burst_status: (&'static str, u32, u32),
    /// Formed induction matrices self-discharge (automation rules gate, set each step).
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub(crate) matrix_leak: bool,
    /// Paired energy-crystal links (src, dst, owner, frequency), sorted by (src, dst).
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub(crate) pylon_links: Vec<(IVec3, IVec3, u64, u32)>,
    /// Cultivator rendering of creature drops runs (automation rules gate, set each step).
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub(crate) creature_rendering_off: bool,
    /// Adjacent piles moderate each other's neutron flux (automation rules gate, set each step).
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub(crate) pile_geometry: bool,
    /// Tests: route with the uncached reference pass instead.
    #[cfg(test)]
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    reference_routing: bool,
    /// Measured state of each power network, parallel to `power`.
    power_stats: Vec<power::NetStats>,
    /// Cable or port -> index into `power`.
    power_net: HashMap<IVec3, usize>,
    /// Factorio-style production and power history.
    pub stats: stats::Production,
    /// The same history per base in `bases`; runtime only.
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub by_base: stats::ByBase,
    /// Player-designed controllers and their library.
    #[cfg_attr(feature="multiplayer", serde(skip))]
    pub chips: chips::Bay,
    /// Programmable display state per block (world rule `vm_blocks`; not saved).
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub(crate) displays: std::collections::BTreeMap<[i32; 3], vm::Display>,
    /// Installed script programs (world rule `script_computer`; not saved).
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub(crate) scripts: Vec<script::Running>,
}

/// Most of one item a single crafting request may ask for.
pub const AUTOCRAFT_MAX_COUNT: u32 = 64;

/// What a bin controller shows for crafting jobs.
#[derive(Clone, Default)]
pub struct AutocraftView {
    /// Craftable items in assets/autocraft.ron row order (the index is the request id).
    pub items: Vec<String>,
    /// Active job: (item, count, step index, step total).
    pub job: Option<(String, u32, usize, usize)>,
    /// How the last job ended.
    pub last: Option<&'static str>,
    /// Requests waiting behind the job, oldest first: (item, count). The index cancels one.
    pub waiting: Vec<(String, u32)>,
    /// A further request can be taken: no job runs, or the waiting list has room.
    pub queue_open: bool,
}

#[derive(Clone, Default)]
pub struct View {
    pub workshop_alerts: Vec<WorkshopAlert>,
    pub air: [f32; SPECIES],
    pub contamination_mg: u64,
    /// Combined item, fluid and chemical stock (PK-13); filled only with logistics.
    pub storage: industry::StorageIndex,
    pub wind: [f32; 2],
    pub workshop: Option<super::workshop::Progress>,
    pub orbital_cell: bool,
    pub orbital_delivery: Option<(u32, IVec3)>,
    pub meridian_terminal: Option<IVec3>,
    pub iron_line: Option<&'static str>,
    pub gate_line: Option<String>,
    pub primer_line: Option<String>,
    pub fabrication: std::sync::Arc<chips::production::Production>,
    pub fabrication_site: Option<IVec3>,
    pub fabrication_node: Option<Node>,
    pub habitats: super::habitats::View,
    pub kits: KindCounts,
    pub bench: bool,
    pub focused: Option<(IVec3, Node)>,
    pub cells_per_metre: i32,
    /// Cable network of the focused machine.
    pub focused_grid: Option<power::NetStats>,
    pub focused_thermal_pairs: Option<[power::ThermalPair; 2]>,
    /// Faces with a real connection on the focused conduit.
    pub focused_links: u8,
    /// Energy pool (stored, capacity, rate) of a focused storage assembly.
    pub focused_pool: Option<(u32, u32, u32)>,
    /// Combined bin contents served by a focused bin controller.
    pub focused_network: Vec<super::inventory::ItemStack>,
    /// Why a focused bin controller's binding fails, if it does.
    pub focused_binding_issue: Option<&'static str>,
    /// Linked access points of a focused bin controller, one line each.
    pub focused_access: Vec<String>,
    /// Crafting section of a focused bin controller; None while autocraft is off.
    pub focused_autocraft: Option<AutocraftView>,
    /// Assemblers offer the Step Crafter mode (autocraft system on).
    pub step_crafter: bool,
    /// Factory health: what every assembly is doing, and the main limit.
    pub health: overview::Summary,
    pub outposts: Vec<overview::Outpost>,
    pub fuel_order: Option<fuel_order::View>,
    pub stock_reserve: Option<stock_order::View>,
    /// Production totals and the span (s) they cover: last minute, last hour.
    pub minute: (stats::Sample, f32),
    pub hour: (stats::Sample, f32),
    /// Machine kind with the most stalled machines on the latest tick, and the count.
    pub worst_stalled: (&'static str, u32),
    /// Generation and draw per second over the last minute (units).
    pub power_history: Vec<(u64, u64)>,
    pub count: usize,
    /// Chip library snapshot and the focused machine's controller.
    pub chips: Option<std::sync::Arc<engine_chip::library::Library>>,
    pub controller: Option<chips::Diagnostics>,
    pub bench_chips: bool,
    /// Chip bay clock (1/120 s ticks), for lot progress.
    pub chips_now: u64,
}

#[derive(Clone, Copy)]
pub struct WorkshopAlert {
    pub source: IVec3,
    pub target: IVec3,
    pub kind: Kind,
    pub health: overview::Health,
}

#[derive(Clone, Copy)]
#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
pub enum Action {
    ToolWorkshop(super::tool_workshop::Action),
    Resonance(super::adventure::resonance::Action),
    Habitat(super::habitats::Action),
    /// Machine-specific target, such as quarry depth or assembler recipe.
    SetTarget(IVec3, u32),
    Craft(Kind),
    Select(Kind),
    CraftSword(u32),
    SelectSword(u32),
    CookRations,
    EatRation,
    Load(IVec3),
    Collect(IVec3),
    /// Move `amount` units between an input buffer and the pack.
    /// `deposit` sends pack → input. `u32::MAX` means the whole compartment.
    BufferMove(IVec3, usize, u32, bool),
    ContainerClick(IVec3, usize, bool, bool),
    Toggle(IVec3),
    /// Close or reopen one face of a conduit (face index into `DIRS`).
    ToggleSide(IVec3, u8),
    Upgrade,
    SetRecipe(IVec3, u32),
    SetFilter(IVec3, Option<usize>),
    UpgradeMachine(IVec3),
    Wand,
    SetWandSlot(u32, u32),
    SwapWandSlots(u32, u32),
    /// Replace the held wand's deck with a rune deck packed by `adventure::runes::pack`.
    InscribeWand(u64),
    /// Begin a ritual circle from a phrase packed by `adventure::runes::pack_phrase`.
    DrawCircle(u64),
    /// Bind a phrase packed by `adventure::runes::pack_program` to the held wand for the
    /// native rune path; `u64::MAX` releases the binding.
    BindRunes(u64),
    SetWandMode(u32),
    Drain(IVec3),
    /// Fit a material into a tool part. Parameters are `Part`, `Material`.
    FitToolPart(u8, u8),
    ToggleToolModifier(u8),
    ClearToolParts,
    /// Move pack resources a storage container already holds into it.
    QuickStack(IVec3),
    /// Item face role on a machine. Face is a `DIRS` index; role is 0 both, 1 in, 2 out, 3 off.
    SetFace(IVec3, u8, u8),
    PackWaste(IVec3),
    VentGas(IVec3),
    GasOutlet(IVec3, u8, u8),
    FillFuelCell(IVec3),
    RepairGas(IVec3),
    CleanPollution(IVec3),
    SetQuarryDirection(IVec3, u8),
    SetPlacer(IVec3, bool),
    FlushSediment(IVec3),
    InstallMithril(IVec3),
    BinSlot(IVec3, bool),
    ConfigureQuarry(IVec3, quarry::Settings),
    /// Paint the machine with the offhand block; an empty offhand clears it.
    Paint(IVec3),
    /// Bin controller entry click: (controller, combined entry, single).
    NetworkSlot(IVec3, u16, bool),
    /// Craft an assets/autocraft.ron row from the bins: (controller, row, count).
    /// The count is held to 1..=AUTOCRAFT_MAX_COUNT.
    Autocraft(IVec3, u16, u32),
    /// Cancel the active crafting job from this bin controller.
    AutocraftCancel(IVec3),
    /// Drop one waiting crafting request: (controller, index in the waiting list).
    AutocraftCancelWaiting(IVec3, u16),
}

#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
struct Network {
    ports: Vec<IVec3>,
    conduits: Vec<IVec3>,
    /// Cable tier (the `upgrade` of every cable in it); 0 for pipes.
    tier: u32,
    #[cfg_attr(feature = "multiplayer", serde(default, skip_serializing_if = "Vec::is_empty"))]
    overhead: Vec<(IVec3, IVec3)>,
    #[cfg_attr(feature = "multiplayer", serde(default, skip_serializing_if = "Vec::is_empty"))]
    overhead_flow: Vec<u32>,
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    tower_ports: crate::fast_hash::FastMap<IVec3, Vec<IVec3>>,
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    trace: Option<power_trace::Trace>,
    /// Built once with the network. Path searches borrow this instead of
    /// allocating a new set for every ingot.
    pipes: HashSet<IVec3>,
    /// Directed (conduit, neighbour) pairs whose shared face a conduit closed.
    closed: HashSet<(IVec3, IVec3)>,
    /// Item pipe edges that must not pull or push out of the machine.
    #[cfg_attr(feature = "multiplayer", serde(default))]
    no_extract: HashSet<(IVec3, IVec3)>,
    /// Item pipe edges that must not push into the machine.
    #[cfg_attr(feature = "multiplayer", serde(default))]
    no_insert: HashSet<(IVec3, IVec3)>,
}
impl Network {
    fn new(ports: Vec<IVec3>, conduits: Vec<IVec3>) -> Self {
        let pipes = conduits.iter().copied().collect();
        Self {
            ports,
            conduits,
            pipes,
            closed: HashSet::new(),
            no_extract: HashSet::new(),
            no_insert: HashSet::new(),
            tier: 0,
            overhead: Vec::new(),
            overhead_flow: Vec::new(),
            tower_ports: Default::default(),
            trace: None,
        }
    }
}

/// Fraction of a water-port machine's buffer that is full.
pub fn tank_level(n: &Node) -> f32 {
    n.water as f32 / extraction::water_capacity(n.kind, n.upgrade) as f32
}

/// Plans and commits an autocraft job against a named stock; the error says why it was refused.
pub fn request_autocraft(world: &mut World, stock: &mut std::collections::BTreeMap<String, u32>, item: &str, count: u32) -> Result<(), String> {
    if !world.rules.systems.enabled("autocraft") { return Err("system off".into()); }
    if world.factory.autocraft.is_some() { return autocraft_wait(world, item, count, None, stock.clone()); }
    let mut job = autocraft::request(stock, item, count).map_err(|e| e.to_string())?;
    job.bound = job.plan.steps.first().is_some_and(|s| autocraft_machine_present(world, &s.machine));
    world.factory.autocraft = Some(job);
    world.factory.autocraft_stored = None;
    Ok(())
}

/// Queues a request behind the running job. It takes no stock until it starts.
fn autocraft_wait(world: &mut World, item: &str, count: u32, source: Option<IVec3>, stock: std::collections::BTreeMap<String, u32>) -> Result<(), String> {
    if !autocraft::load().iter().any(|r| r.item == item) {
        return Err(autocraft::PlanErr::Missing(item.to_string(), count).to_string());
    }
    if world.factory.autocraft_waiting.len() >= autocraft::MAX_WAITING { return Err("crafting queue is full".into()); }
    world.factory.autocraft_waiting.push(autocraft::Waiting { item: item.to_string(), count, source, stock });
    Ok(())
}

/// Requests waiting behind the running autocraft job.
pub fn autocraft_waiting(world: &World) -> usize {
    world.factory.autocraft_waiting.len()
}

/// Waiting requests, oldest first: (recipe item, count).
pub fn autocraft_waiting_list(world: &World) -> Vec<(&str, u32)> {
    world.factory.autocraft_waiting.iter().map(|w| (w.item.as_str(), w.count)).collect()
}

/// Drops the waiting request at `index` (it holds no stock, so nothing is returned);
/// false when there is no such request. The running job is untouched.
pub fn cancel_autocraft_waiting(world: &mut World, index: usize) -> bool {
    if index >= world.factory.autocraft_waiting.len() { return false; }
    world.factory.autocraft_waiting.remove(index);
    true
}

/// Starts the oldest waiting request once no job runs. One that can no longer
/// be planned is dropped and recorded as cancelled.
fn autocraft_start_waiting(world: &mut World) {
    if world.factory.autocraft.is_some() || world.factory.autocraft_waiting.is_empty() { return; }
    let mut next = world.factory.autocraft_waiting.remove(0);
    let started = match next.source {
        Some(at) => request_autocraft_from_bins(world, at, &next.item, next.count),
        None => request_autocraft(world, &mut next.stock, &next.item, next.count),
    };
    if started.is_err() {
        world.factory.autocraft_last = Some(autocraft::Outcome::Cancelled { item: next.item, step: 0, returned: Default::default() });
    }
}

/// True when an enabled machine whose kind matches `name` (an assets/autocraft.ron machine) stands in the world.
fn autocraft_machine_present(world: &World, name: &str) -> bool {
    let key = name.trim().to_ascii_lowercase().replace(['_', '-', ' '], "");
    if key == "stepcrafter" {
        return world.factory.nodes.values()
            .any(|n| n.kind == Kind::Assembler && n.mode == assembler::STEP_CRAFTER && n.enabled);
    }
    let Some(kind) = Kind::ALL.into_iter().find(|k| format!("{k:?}").to_ascii_lowercase() == key) else { return false };
    world.factory.nodes.values().any(|n| n.kind == kind && n.enabled)
}

/// Active autocraft job's blocked state: (bound to a machine, fixed steps blocked in a row).
pub fn autocraft_blocked(world: &World) -> Option<(bool, u32)> {
    world.factory.autocraft.as_ref().map(|j| (j.bound, j.blocked))
}

/// Cancels the active autocraft job and records what it gave back; false when none was running.
pub fn cancel_autocraft(world: &mut World) -> bool {
    let source = world.factory.autocraft.as_ref().and_then(|j| j.source);
    let Some(outcome) = autocraft::cancel_job(&mut world.factory.autocraft) else { return false };
    world.factory.autocraft_last = Some(outcome);
    autocraft_return(world, source);
    true
}

/// Storage item an assets/autocraft.ron name stands for, when a resource shares its key.
fn autocraft_item(name: &str) -> Option<super::inventory::Item> {
    let key = autocraft::stock_key(name);
    let index = engine_content::factory_resources::NAMES.iter().position(|n| autocraft::stock_key(n) == key)?;
    u8::try_from(index).ok().map(super::inventory::Item::Resource)
}

/// Crafting section for the bin controller at `at`; None when the system is off or `at` is not a controller.
pub fn autocraft_view(world: &World, at: IVec3) -> Option<AutocraftView> {
    if !world.rules.systems.enabled("autocraft") { return None; }
    let at = anchor(at, step(world));
    if !world.factory.nodes.get(&at).is_some_and(bin_network::is) { return None; }
    Some(AutocraftView {
        items: autocraft::load().iter().map(|r| autocraft::label(&r.item)).collect(),
        job: autocraft_status(world).map(|(item, count, step, steps, ..)| (autocraft::label(item), count, step, steps)),
        last: autocraft_last(world).map(|(state, ..)| if state == "done" { "Done" } else { "Cancelled" }),
        waiting: world.factory.autocraft_waiting.iter().map(|w| (autocraft::label(&w.item), w.count)).collect(),
        queue_open: world.factory.autocraft.is_none() || world.factory.autocraft_waiting.len() < autocraft::MAX_WAITING,
    })
}

/// Bin stock behind the controller at `at`, by assets/autocraft.ron name; None when `at` is not a bin controller.
pub fn autocraft_bin_stock(world: &World, at: IVec3) -> Option<std::collections::BTreeMap<String, u32>> {
    let at = anchor(at, step(world));
    if !world.factory.nodes.get(&at).is_some_and(bin_network::is) { return None; }
    let totals = bin_network::totals(world, at);
    let mut stock = std::collections::BTreeMap::new();
    for name in autocraft::names(&autocraft::load()) {
        let Some(item) = autocraft_item(&name) else { continue };
        let count: u32 = totals.iter().filter(|s| s.item == item).fold(0, |a, s| a.saturating_add(s.count));
        if count > 0 { stock.insert(name, count); }
    }
    Some(stock)
}

/// Plans a job against the bins behind the controller at `at` and withdraws its reservation from them.
/// A plan that cannot be met takes nothing. A cancel puts the unspent stock back in the same bins.
pub fn request_autocraft_from_bins(world: &mut World, at: IVec3, item: &str, count: u32) -> Result<(), String> {
    let at = anchor(at, step(world));
    let mut stock = autocraft_bin_stock(world, at).ok_or("not a bin controller")?;
    if world.factory.autocraft.is_some() && world.rules.systems.enabled("autocraft") {
        return autocraft_wait(world, item, count, Some(at), Default::default());
    }
    request_autocraft(world, &mut stock, item, count)?;
    let reserved = world.factory.autocraft.as_ref().map(|j| j.plan.reserved.clone()).unwrap_or_default();
    for (name, n) in reserved {
        if let Some(item) = autocraft_item(&name) { bin_network::take(world, at, item, n); }
    }
    if let Some(job) = world.factory.autocraft.as_mut() { job.source = Some(at); }
    Ok(())
}

/// Puts a cancelled job's unspent stock back in the bins it came from. What no bin can hold is not stored.
fn autocraft_return(world: &mut World, source: Option<IVec3>) {
    let Some(at) = source else { return };
    let Some(autocraft::Outcome::Cancelled { returned, .. }) = world.factory.autocraft_last.clone() else { return };
    for (name, n) in returned {
        if let Some(item) = autocraft_item(&name) { bin_network::give(world, at, item, n); }
    }
}

/// Stores a finished bin job's output in the bins its stock came from and records
/// (stored, did not fit). An output with no storage resource, or no room, is not stored.
fn autocraft_deposit(world: &mut World, source: Option<IVec3>) {
    let Some(at) = source else { return };
    let Some(autocraft::Outcome::Done { item, count }) = world.factory.autocraft_last.clone() else { return };
    let left = match autocraft_item(&item) {
        Some(item) => bin_network::give(world, at, item, count),
        None => count,
    };
    world.factory.autocraft_stored = Some((count.saturating_sub(left), left.min(count)));
}

/// Output of the last finished bin job: (stored in the bins, did not fit).
pub fn autocraft_stored(world: &World) -> Option<(u32, u32)> {
    world.factory.autocraft_stored
}

/// How the last autocraft job ended: (state, item, count made, step reached, stock returned).
pub fn autocraft_last(world: &World) -> Option<(&'static str, &str, u32, usize, std::collections::BTreeMap<String, u32>)> {
    Some(match world.factory.autocraft_last.as_ref()? {
        autocraft::Outcome::Done { item, count } => ("done", item.as_str(), *count, 0, Default::default()),
        autocraft::Outcome::Cancelled { item, step, returned } => ("cancelled", item.as_str(), 0, *step, returned.clone()),
    })
}

/// Active autocraft job: (item, count, step index, step total, steps left in the current step, reserved stock).
pub fn autocraft_status(world: &World) -> Option<(&str, u32, usize, usize, u32, &std::collections::BTreeMap<String, u32>)> {
    let job = world.factory.autocraft.as_ref()?;
    Some((&job.item, job.count, job.step, job.plan.steps.len(), job.left, &job.plan.reserved))
}

/// Running signal display: (steps run, lit cells, first lit row, cell hash).
pub fn signal_display_status(world: &World) -> Option<(u64, usize, Option<usize>, u64)> {
    signal::display_status(&world.factory.signal_display)
}

/// Every running display program: (id, lit cells, first lit row), plus the input channels.
pub fn signal_display_rows(world: &World) -> Option<(Vec<(&'static str, usize, Option<usize>)>, [u8; signal::INPUT_CHANNELS])> {
    signal::display_rows(&world.factory.signal_display)
}

/// Graph outputs on the power signal scale: (program id, level 0..=15, lamp lit, gauge text).
pub fn signal_display_outputs(world: &World) -> Option<Vec<(&'static str, u8, bool, String)>> {
    let outs = signal::display_outputs(&world.factory.signal_display)?;
    Some(outs.into_iter().map(|(id, level)| {
        let strength = u32::from(level);
        (id, level, power::signal_lamp_lit(strength, 1), power::fmt_signal_gauge(strength, u32::from(signal::MAX_LEVEL)))
    }).collect())
}

/// Register state per program that has registers: (id, register nodes, registers set).
pub fn signal_display_registers(world: &World) -> Option<Vec<(&'static str, usize, usize)>> {
    signal::display_registers(&world.factory.signal_display)
}

pub fn step(world: &World) -> i32 {
    (1.0 / world.voxel_scale.meters()).round() as i32
}

/// Samples environmental inputs when the factory is ready to use them.
pub(crate) fn tick_power(world: &mut World, dt: f32) {
    use super::adventure::hedrons;
    hedrons::advance_containment(world);
    if world.rules.systems.enabled("autocraft") {
        autocraft_start_waiting(world);
        let machine = world.factory.autocraft.as_ref().and_then(autocraft::machine_due)
            .map(|name| autocraft_machine_present(world, name));
        let source = world.factory.autocraft.as_ref().and_then(|j| j.source);
        autocraft::tick_job(&mut world.factory.autocraft, &mut world.factory.autocraft_last, machine);
        if source.is_some() && world.factory.autocraft.is_none() {
            autocraft_return(world, source);
            autocraft_deposit(world, source);
        }
    }
    let size = step(world);
    let mut passive = HashMap::new();
    let mut tap_activity = None;
    let mut power_networks = None;
    if world.factory.accumulator + dt.clamp(0.0, TICK_SECONDS * catch_up_steps() as f32) >= TICK_SECONDS {
        // The row must exist: an unknown system id reads as on.
        let signals_on = super::systems::def("signal_network").is_some() && world.rules.systems.enabled("signal_network");
        // Channels: machines placed, machines switched on (counted only while on).
        let signal_inputs = if signals_on {
            let on = world.factory.nodes.iter().filter(|(_, node)| node.enabled).count();
            let charged = world.factory.nodes.iter().filter(|(_, node)| node.energy > 0).count();
            [world.factory.nodes.len().min(15) as u8, on.min(15) as u8, charged.min(15) as u8]
        } else {
            [0; signal::INPUT_CHANNELS]
        };
        // Access channel: the highest reader level of assets/security.ron (0 ready, 1 locked, 2 alarm).
        let access_level = if signals_on {
            crate::local_commands::security_table().rules.iter()
                .map(|rule| engine_net::security::rule_state(rule, &world.access_log).signal()).max().unwrap_or(0)
        } else {
            0
        };
        if signals_on {
            let seen = world.factory.nodes.len() as u32;
            if world.factory.pulse_observer.step(seen) {
                world.factory.pulse_edges = world.factory.pulse_edges.saturating_add(1);
            }
        }
        signal::tick_display_access(&mut world.factory.signal_display, signals_on, &signal_inputs, access_level);
        if !world.factory.topology || world.factory.wire_terrain.changed(world) {
            let mut terrain = transmission::Terrain::default();
            power_networks = Some(world.factory.power_networks(size, |a, b| terrain.obstruction(world, a, b).is_none()));
            world.factory.wire_terrain = terrain;
        }
        let mut contacts = std::mem::take(&mut world.factory.thermal_contacts);
        contacts.begin(world);
        for (&p, node) in &world.factory.nodes {
            if node.enabled && node.kind == Kind::Generator
                && node.mode != super::adventure::hedrons::TAP_MODE && power::passive_rating(node.mode).is_some()
            {
                passive.insert(p, power::sample_passive(world, p, size, node.mode, &mut contacts));
            }
        }
        contacts.end();
        world.factory.thermal_contacts = contacts;
        let mut activity = hedrons::take_tap_activity(world);
        power::sample_hedron_taps(world, size, &mut passive, &mut activity);
        if world.rules.systems.enabled("automation") {
            power::debit_waterwheels(world, size, &passive);
        }
        tap_activity = Some(activity);
        world.factory.sap_trees = sap::sample(world, size);
        ritual::step(world);
        let emp_lost = emp::pulse(world);
        // Energy burned by a pulse is accounted as a loss, not silently vanished.
        world.factory.stats.leak(emp_lost.min(u64::from(u32::MAX)) as u32);
        forcefield::tick(world);
        let mut sunlit = Vec::new();
        if world.rules.systems.enabled("automation") {
            for (&p, node) in &world.factory.nodes {
                if node.enabled && node.kind == Kind::Washer && node.mode == recipes::SOLAR_WASH_MODE
                    && power::sky_light(world, p, size, 1.0).is_ok_and(|light| light >= recipes::SOLAR_WASH_MIN_LIGHT)
                {
                    sunlit.push(p);
                }
            }
        }
        sunlit.sort_unstable_by_key(|p| p.to_array());
        world.factory.sunlit_washers = sunlit;
        let mut dirty = Vec::new();
        if world.rules.systems.enabled("automation") {
            for (&p, node) in &world.factory.nodes {
                if node.kind == Kind::Assembler && !super::industry::cleanroom_ok(world, p) {
                    dirty.push(p);
                }
            }
        }
        dirty.sort_unstable_by_key(|p| p.to_array());
        world.factory.contaminated = dirty;
    }
    // Essence-binding batches draw on the player's experience while automation is on.
    let mut xp = if world.rules.systems.enabled("automation") { Some(world.progression.xp) } else { None };
    world.factory.steel_grading = world.rules.systems.enabled("automation");
    world.factory.energy_hatches = world.rules.systems.enabled("automation");
    world.factory.mana_bursts = world.rules.systems.enabled("magic");
    world.factory.matrix_leak = world.rules.systems.enabled("automation");
    world.factory.creature_rendering_off = !world.rules.systems.enabled("automation");
    world.factory.pile_geometry = world.rules.systems.enabled("automation");
    let fires = world.factory.accumulator + dt.clamp(0.0, TICK_SECONDS * catch_up_steps() as f32) >= TICK_SECONDS;
    let slept = if fires { keep_awake::suspend(&mut world.factory) } else { Vec::new() };
    world.factory.tick_with_power(dt, size, power_networks, |p| passive.get(&p).copied(), xp.as_mut());
    if fires {
        keep_awake::resume(&mut world.factory, slept);
        emp::mark(world);
        forcefield::mark(world);
        if world.rules.systems.enabled("vm_blocks") {
            // Snapshot slot 1: the signal network's "machines switched on" level
            // (0..=15) while that system is on, else 0 as before.
            let signals_on = super::systems::def("signal_network").is_some() && world.rules.systems.enabled("signal_network");
            let signal = if signals_on { world.factory.nodes.values().filter(|node| node.enabled).count().min(15) as i32 } else { 0 };
            vm::tick_displays(&mut world.factory, signal);
        } else if !world.factory.displays.is_empty() {
            world.factory.displays.clear();
        }
    }
    ritual::apply_status(world);
    if let Some(xp) = xp {
        world.progression.xp = xp;
    }
    if let Some(activity) = tap_activity {
        hedrons::publish_tap_activity(world, activity);
    }
    use super::goals::Event;
    for (made, event) in [
        (std::mem::take(&mut world.factory.drill_delivery), Event::DrillDelivered),
        (std::mem::take(&mut world.factory.furnace_ingot), Event::FurnaceIngot),
        (std::mem::take(&mut world.factory.waterwheel_turning), Event::WaterwheelTurning),
    ] {
        if made
            && (event != Event::WaterwheelTurning
                || (world.rules.systems.enabled("automation") && crate::dev_switches::is_set("VOXEL_PRIMER_WATERWHEEL")))
        {
            world.factory.milestones |= event.bit();
            world.goals.note_production(event);
        }
    }
}

#[cfg(feature = "multiplayer")]
fn is_zero(bits: &u32) -> bool { *bits == 0 }

impl Factory {
    pub(super) fn archive_thermal_contacts(&mut self, chunk: IVec3, version: u64, data: &super::ChunkData) {
        self.thermal_contacts.archive(chunk, version, data);
    }

    pub(super) fn input_reserved(&self, pos: IVec3, resource: usize) -> u32 {
        self.reserved.get(&(pos, resource)).copied().unwrap_or(0)
    }
}
pub fn anchor(p: IVec3, size: i32) -> IVec3 {
    IVec3::new(
        p.x.div_euclid(size),
        p.y.div_euclid(size),
        p.z.div_euclid(size),
    ) * size
}
pub fn cells(p: IVec3, size: i32) -> Vec<IVec3> {
    let mut out = Vec::with_capacity((size * size * size) as usize);
    for y in 0..size {
        for z in 0..size {
            for x in 0..size {
                out.push(p + IVec3::new(x, y, z));
            }
        }
    }
    out
}
fn near(world: &World, p: IVec3, player: Vec3) -> bool {
    ((p.as_vec3() + Vec3::splat(step(world) as f32 * 0.5)) - player).length()
        * world.voxel_scale.meters()
        <= 7.0
}
pub(crate) fn at_bench(world: &World, player: Vec3) -> bool {
    world
        .factory
        .bench
        .is_some_and(|p| near(world, p, player) && world.get(p) == B::Workbench)
}
/// Operating status of the machine the player currently has open and in reach.
pub fn focused_status(world: &World, player: Vec3) -> Option<&'static str> {
    world
        .factory
        .focus
        .filter(|p| near(world, *p, player))
        .and_then(|p| world.factory.nodes.get(&p))
        .map(|n| n.status)
}
pub(super) fn fabrication_site(world: &World, player: Vec3) -> Option<IVec3> {
    world.factory.focus.filter(|p| world.factory.nodes.get(p)
        .is_some_and(|n| n.kind == Kind::Fabricator) && near(world, *p, player))
        .or_else(|| world.factory.nodes.iter()
            .filter(|(p, n)| n.kind == Kind::Fabricator && near(world, **p, player))
            .map(|(p, _)| *p).min_by_key(|p| (p.x, p.y, p.z)))
}

pub fn view(world: &World, player: Vec3, production: bool, logistics: bool) -> View {
    let lab = fabrication_site(world, player);
    let cfg = world.sample_config();
    use engine_worldgen::meridian_terminal as terminal;
    View {
        workshop_alerts: if logistics { workshop_alerts(world, player) } else { Vec::new() },
        air: world.industry.concentration(player.floor().as_ivec3(), world.voxel_scale.meters()),
        contamination_mg: world.factory.focus.map_or(0, |p| world.industry.contamination(p, world.voxel_scale.meters())),
        storage: if logistics { industry::storage_index(&world.factory) } else { Default::default() },
        wind: world.industry.wind,
        workshop: super::workshop::progress(world),
        orbital_cell: super::orbital::cargo::cell_ready(world),
        orbital_delivery: super::orbital::cargo::cell_delivery(world),
        meridian_terminal: terminal::enabled(&cfg).then(|| {
            (Vec3::new(terminal::X, terminal::floor(&cfg), terminal::Z) * cfg.inv_voxel_meters())
                .floor().as_ivec3()
        }),
        iron_line: None,
        gate_line: None,
        primer_line: None,
        habitats: super::habitats::view(world, player * world.voxel_scale.meters()),
        kits: world.factory.kits,
        bench: at_bench(world, player),
        count: world.factory.nodes.len(),
        focused: world
            .factory
            .focus
            .filter(|p| near(world, *p, player))
            .and_then(|p| world.factory.nodes.get(&p).cloned().map(|n| (p, n))),
        cells_per_metre: step(world),
        focused_grid: world.factory.focus.and_then(|p| world.factory.grid(p)),
        focused_thermal_pairs: world.factory.focus.filter(|p| near(world, *p, player))
            .filter(|p| world.factory.nodes.get(p).is_some_and(|node| {
                node.kind == Kind::Generator && node.mode == power::THERMOELECTRIC_MODE
            }))
            .map(|p| power::thermal_pairs(p, step(world), |face| world.factory.thermal_contacts.peek(world, face))),
        focused_links: world.factory.focus.filter(|p| near(world, *p, player)).map_or(0, |p| {
            let size = step(world);
            (0..6).fold(0, |mask, side| mask | (u8::from(world.factory.conduit_join(p, side, size)) << side))
        }),
        focused_pool: world.factory.focus.and_then(|p| world.factory.pool_of(p)),
        focused_network: world.factory.focus.filter(|p| near(world, *p, player))
            .filter(|p| world.factory.nodes.get(p).is_some_and(bin_network::is))
            .map_or_else(Vec::new, |p| bin_network::totals(world, p)),
        focused_binding_issue: world.factory.focus.filter(|p| near(world, *p, player))
            .filter(|p| world.factory.nodes.get(p).is_some_and(bin_network::is))
            .and_then(|p| bin_network::binding_issue(world, p)),
        focused_access: world.factory.focus.filter(|p| near(world, *p, player))
            .filter(|p| world.factory.nodes.get(p).is_some_and(bin_network::is))
            .map_or_else(Vec::new, |p| {
                let skip = usize::from(bin_network::binding_issue(world, p).is_some());
                bin_network::access_report(world, p).into_iter().skip(skip).collect()
            }),
        focused_autocraft: world.factory.focus.filter(|p| near(world, *p, player))
            .and_then(|p| autocraft_view(world, p)),
        step_crafter: world.rules.systems.enabled("autocraft"),
        health: if production { overview::summarize(&world.factory) } else { Default::default() },
        outposts: Vec::new(),
        fuel_order: if production { fuel_order::view(world, player) } else { None },
        stock_reserve: world.factory.focus.filter(|&p| near(world, p, player))
            .and_then(|p| stock_order::view(&world.factory, p)),
        minute: if production { world.factory.stats.window(false) } else { Default::default() },
        hour: if production { world.factory.stats.window(true) } else { Default::default() },
        worst_stalled: if production { world.factory.stats.worst } else { ("", 0) },
        power_history: if production { world
            .factory
            .stats
            .seconds
            .iter()
            .map(|s| (s.generated, s.drawn))
            .collect() } else { Vec::new() },
        chips: Some(world.factory.chips.library.clone()),
        fabrication: world.factory.chips.production.clone(),
        fabrication_site: lab,
        fabrication_node: lab.and_then(|p| world.factory.nodes.get(&p).cloned()),
        controller: world.factory.focus.and_then(|p| world.factory.chips.diagnostics(p)),
        bench_chips: at_bench(world, player),
        chips_now: world.factory.chips.now(),
    }
}

fn workshop_alerts(world: &World, player: Vec3) -> Vec<WorkshopAlert> {
    const ALERT_LIMIT: usize = 8;
    let mut alerts = Vec::with_capacity(ALERT_LIMIT);
    let rank = |a: &(f32, IVec3, Kind, overview::Health), b: &(f32, IVec3, Kind, overview::Health)| {
        a.0.total_cmp(&b.0).then_with(|| a.1.to_array().cmp(&b.1.to_array()))
    };
    for (&source, node) in &world.factory.nodes {
        let health = overview::classify(node);
        if health.is_problem() {
            let candidate = (source.as_vec3().distance_squared(player), source, node.kind, health);
            let index = alerts.partition_point(|alert| rank(alert, &candidate).is_lt());
            if index < ALERT_LIMIT {
                if alerts.len() == ALERT_LIMIT { alerts.pop(); }
                alerts.insert(index, candidate);
            }
        }
    }
    alerts.into_iter().map(|(_, source, kind, health)| {
        let factory = &world.factory;
        let node = &factory.nodes[&source];
        // Delivered packets are removed immediately. A live shipment still
        // gives us a proven route and reserved capacity at its receiver.
        let target = if node.status == "Output blocked" {
            factory.packets.iter().filter(|p| {
                p.src == source && node.output.get(p.item).is_some_and(|&n| n != 0)
                    && factory.nodes.get(&p.dst).is_some_and(|receiver| {
                        let reserved = factory.reserved.get(&(p.dst, p.item)).copied().unwrap_or(0);
                        receiver.input[p.item].saturating_add(reserved) >= CAPACITY
                    })
            }).min_by_key(|p| (p.path.len(), p.dst.to_array())).map_or(source, |p| p.dst)
        } else {
            source
        };
        WorkshopAlert { source, target, kind, health }
    }).collect()
}

pub fn action(world: &mut World, player: Vec3, action: Action) -> Option<B> {
    if !super::interaction::actor_can_interact(world) { return None; }
    // Access: with `machine_use` set in assets/security.ron, a role that rule does not
    // admit operates no machine panel. Unset (the default), every role does as before.
    let security = crate::local_commands::security_table();
    if let Some(rule) = security.use_rule() {
        let role = world.access_roster.role_of(&engine_net::security::LOCAL_PEER);
        if !security.may_use(role, &world.access_log) {
            world.expedition.say(format!("{}: Refused.", rule.label));
            return None;
        }
    }
    match action {
        Action::ToolWorkshop(a) => {
            if !world.rules.systems.enabled("forging") { world.expedition.say("Tool Forging Disabled"); }
            else if at_bench(world, player) { super::tool_workshop::action(world, a); }
            else { world.expedition.say("Workbench Required"); }
        }
        Action::BinSlot(p, single) => {
            if near(world, p, player)
                && let Some(node) = world.factory.nodes.get_mut(&p).filter(|n| bin::is_bin(n))
            {
                bin::click(node, &mut world.inventory, single);
                world.sync_from_inventory();
            }
            return None;
        }
        Action::NetworkSlot(p, index, single) => {
            if near(world, p, player)
                && world.rules.systems.enabled("automation")
                && world.factory.nodes.get(&p).is_some_and(bin_network::is)
            {
                bin_network::click(world, p, index, single);
                world.sync_from_inventory();
            }
            return None;
        }
        Action::Autocraft(p, row, count) => {
            let count = count.clamp(1, AUTOCRAFT_MAX_COUNT);
            if !near(world, p, player) {
                world.expedition.say("Move within 7 metres of the machine.");
            } else if let Some(item) = autocraft::load().get(row as usize).map(|r| r.item.clone()) {
                let waiting = autocraft_waiting(world);
                match request_autocraft_from_bins(world, p, &item, count) {
                    Ok(()) if autocraft_waiting(world) > waiting => world.expedition.say(format!("Crafting Queued: {} · {count}x", autocraft::label(&item))),
                    Ok(()) => world.expedition.say(format!("Crafting: {} · {count}x", autocraft::label(&item))),
                    Err(e) => world.expedition.say(format!("Crafting Refused: {}", autocraft::label(&e))),
                }
            }
            return None;
        }
        Action::AutocraftCancel(p) => {
            if near(world, p, player)
                && world.factory.nodes.get(&p).is_some_and(bin_network::is)
                && cancel_autocraft(world)
            {
                world.expedition.say("Crafting Cancelled");
            }
            return None;
        }
        Action::AutocraftCancelWaiting(p, index) => {
            if near(world, p, player)
                && world.factory.nodes.get(&p).is_some_and(bin_network::is)
                && cancel_autocraft_waiting(world, index as usize)
            {
                world.expedition.say("Crafting Request Removed");
            }
            return None;
        }
        Action::QuickStack(p) | Action::Load(p)
            if world.factory.nodes.get(&p).is_some_and(bin_network::is) =>
        {
            if !near(world, p, player) {
                world.expedition.say("Move within 7 metres of the machine.");
            } else if !world.rules.systems.enabled("automation") {
                world.expedition.say("Automation Disabled");
            } else {
                if matches!(action, Action::QuickStack(_)) {
                    bin_network::quick_stack(world, p);
                } else {
                    bin_network::deposit_held(world, p);
                }
                world.sync_from_inventory();
            }
            return None;
        }
        Action::ContainerClick(p, item, right, shift) => {
            if !near(world, p, player) || item >= RESOURCE_COUNT { return None; }
            let Some(node) = world.factory.nodes.get_mut(&p).filter(|n| n.kind == Kind::Storage) else { return None };
            use super::inventory::{Item, ItemStack};
            let kind = Item::Resource(item as u8);
            if shift {
                let count = node.input[item] / 64;
                let (inserted, _) = world.inventory.try_insert_pack_first(ItemStack::new(kind, count));
                node.input[item] -= inserted * 64;
            } else if let Some(mut cursor) = world.inventory.cursor {
                if cursor.item == kind && node.accepts(item) {
                    let reserved = world.factory.reserved.get(&(p, item)).copied().unwrap_or(0);
                    let room = CAPACITY.saturating_sub(node.input[item].saturating_add(reserved)) / 64;
                    let n = cursor.count.min(room).min(if right { 1 } else { u32::MAX });
                    node.input[item] += n * 64;
                    cursor.count -= n;
                    world.inventory.cursor = (cursor.count > 0).then_some(cursor);
                }
            } else {
                let count = (node.input[item] / 64).min(world.inventory.stack_limit(kind));
                let n = if right { count.div_ceil(2) } else { count };
                if n > 0 {
                    node.input[item] -= n * 64;
                    world.inventory.cursor = Some(ItemStack::new(kind, n));
                }
            }
            world.sync_from_inventory();
        }
        Action::Resonance(action) => {
            let bench = at_bench(world, player);
            super::adventure::resonance::action(world, bench, action);
        }
        Action::Habitat(action) => {
            super::habitats::action(world, player * world.voxel_scale.meters(), action);
        }
        Action::CraftSword(tier) => {
            let owned = world.adventure.owns_weapon(tier);
            if !at_bench(world, player) {
                world
                    .expedition
                    .say("Use a workbench to assemble a weapon.");
            } else if !matches!(tier, 1 | 2 | 5 | 6 | 7 | 8) {
                world.expedition.say("Unknown weapon recipe.");
            } else if owned {
                world.expedition.say("You already carry this weapon.");
            } else if world.expedition.pay(super::adventure::sword_recipe(tier)) {
                world.adventure.add_weapon(tier);
                world.adventure.select_weapon(tier);
                world.expedition.say(format!(
                    "{} crafted and equipped.",
                    super::adventure::sword_name(tier)
                ));
            } else {
                world
                    .expedition
                    .say("Missing sword ingredients. Check the recipe in Crafting.");
            }
        }
        Action::SelectSword(tier) => {
            if world.adventure.select_weapon(tier) {
                world.expedition.say(if tier == 0 {
                    "Sword put away. Left-click still strikes."
                } else {
                    "Sword equipped. Left-click to strike."
                });
            }
        }
        Action::FitToolPart(part, material) => {
            use super::adventure::tinkering::{self, Material, Part};
            let Some(part) = Part::from_u8(part) else {
                world.expedition.say("Unknown tool part.");
                return None;
            };
            let Some(material) = Material::from_u8(material) else {
                world.expedition.say("Unknown fitting material.");
                return None;
            };
            if !at_bench(world, player) {
                world
                    .expedition
                    .say("Fit tool parts at a workbench. Press F at one first.");
            } else if world.adventure.weapon == 0 {
                world
                    .expedition
                    .say("Equip a melee weapon before fitting its parts.");
            } else {
                let current = match part {
                    Part::Head => world.adventure.tool_head,
                    Part::Binding => world.adventure.tool_bind,
                    Part::Grip => world.adventure.tool_grip,
                };
                if current == material.as_u8() {
                    world.expedition.say(format!(
                        "{} is already fitted in the {}.",
                        material.name(),
                        part.label().to_lowercase()
                    ));
                } else if world.expedition.pay(tinkering::part_cost(part, material)) {
                    world.adventure.fit_part(part, material);
                    world.expedition.say(format!(
                        "{} {} fitted. {}",
                        material.name(),
                        part.label().to_lowercase(),
                        material.trait_detail()
                    ));
                } else {
                    world
                        .expedition
                        .say("Missing fitting materials. Check the Forge costs.");
                }
            }
        }
        Action::ToggleToolModifier(bit) => {
            use super::adventure::tinkering;
            let Some(modifier) = tinkering::modifier(bit) else {
                world.expedition.say("Unknown tool modifier.");
                return None;
            };
            if !at_bench(world, player) {
                world
                    .expedition
                    .say("Modify tools at a workbench. Press F at one first.");
            } else if world.adventure.weapon == 0 {
                world
                    .expedition
                    .say("Equip a melee weapon before modifying it.");
            } else if world.adventure.has_modifier(bit) {
                world.adventure.toggle_modifier(bit);
                world
                    .expedition
                    .say(format!("{} modifier removed.", modifier.name));
            } else if world.expedition.pay(modifier.cost) {
                world.adventure.toggle_modifier(bit);
                world
                    .expedition
                    .say(format!("{} installed. {}", modifier.name, modifier.detail));
            } else {
                world
                    .expedition
                    .say("Missing modifier materials. Check the Forge costs.");
            }
        }
        Action::ClearToolParts => {
            if !at_bench(world, player) {
                world.expedition.say("Strip fittings at a workbench.");
            } else {
                world.adventure.clear_fittings();
                world
                    .expedition
                    .say("Fittings stripped back to copper. Installed modifiers were kept.");
            }
        }
        Action::CookRations => {
            let recipe = super::adventure::ration_recipe();
            if !at_bench(world, player) {
                world
                    .expedition
                    .say("Use a workbench to prepare fungal rations.");
            } else if world.adventure.rations > 65533 {
                world.expedition.say("Ration pack is full.");
            } else if world.expedition.pay(recipe) {
                world.adventure.rations += 2;
                world.expedition.say(
                    "Prepared two fungal rations. Eat them from Pack to restore hunger and health.",
                );
            } else {
                world
                    .expedition
                    .say("Need fungal biomass and lumen fibre to prepare rations.");
            }
        }
        Action::EatRation => {
            if !world.eat_food(super::inventory::FoodKind::FungalRation, None) {
                if world.adventure.rations == 0 {
                    world
                        .expedition
                        .say("No rations. Prepare them from fungal biomass and lumen fibre.");
                } else {
                    world.expedition.say("Hunger is already full.");
                }
            }
        }
        Action::Select(kind) => {
            if world.factory.kits[kind as usize] > 0 {
                return Some(kind.block());
            }
            world.expedition.say("Craft a kit first.");
        }
        Action::Craft(kind) => {
            if !at_bench(world, player) {
                world
                    .expedition
                    .say("Use F at a workbench, then open E nearby to craft.");
            } else if world.factory.kits[kind as usize] > 4096 - kind.yield_count() {
                world.expedition.say("Kit inventory is full.");
            } else if !kind.components().is_empty() {
                match world.inventory.craft_machine_kit(kind) {
                    Ok(stack) => {
                        world.sync_from_inventory();
                        world.inventory.notify_pickup(stack.item, stack.count);
                        return Some(kind.block());
                    }
                    Err(super::inventory::CraftBlocker::OutputSpace) => world.expedition.say("Inventory Full"),
                    Err(_) => world.expedition.say("Missing Ingredients"),
                }
            } else if !world.inventory.can_insert(super::inventory::ItemStack {
                item: super::inventory::Item::Block(kind.block()),
                count: kind.yield_count(),
            }) {
                world
                    .inventory
                    .notify_overflow(super::inventory::Item::Block(kind.block()));
                world
                    .expedition
                    .say("Inventory full — make room in your pack before crafting.");
            } else if world.expedition.pay(kind.recipe()) {
                world.factory.kits[kind as usize] += kind.yield_count();
                world.reconcile_legacy_to_inventory();
                world.expedition.say(format!(
                    "Crafted {} × {}. Right-click to place on the metre grid.",
                    kind.yield_count(),
                    kind.name()
                ));
                return Some(kind.block());
            } else {
                world
                    .expedition
                    .say("Missing ingredients. See the workbench recipe list in E.");
            }
        }
        Action::Upgrade => {
            if !at_bench(world, player) {
                world
                    .expedition
                    .say("Return to your workbench to assemble tools.");
            } else {
                let tier = world.expedition.tool_tier;
                let recipe: &[(usize, u32)] = if tier == 0 {
                    &[(6, 128), (7, 64), (4, 128)]
                } else {
                    &[(8, 256), (5, 128), (4, 128)]
                };
                if tier < 2 && world.expedition.pay(recipe) {
                    world.expedition.tool_tier += 1;
                    world.expedition.say(
                        "Bore upgraded. F excavates connected rock; carry lumen fibre for fuel.",
                    );
                } else {
                    world
                        .expedition
                        .say("Check the bore recipe in your field journal.");
                }
            }
        }
        Action::SetWandSlot(slot, spell) => {
            if !super::adventure::wands::fits_instrument(spell, world.adventure.loadout.mode) {
                world.expedition.say("Concentration requires a grimoire");
            } else {
                world.adventure.set_wand_slot(slot, spell);
            }
        }
        Action::SwapWandSlots(a, b) => {
            world.adventure.swap_wand_slots(a, b);
        }
        Action::DrawCircle(phrase) => {
            let feet = player * world.voxel_scale.meters();
            let mut adventure = std::mem::take(&mut world.adventure);
            let outcome = adventure.draw_circle(world, feet, phrase);
            world.adventure = adventure;
            match outcome {
                Ok(seconds) => world.expedition.say(format!("Ritual: {seconds:.0}s")),
                Err(reason) => world.expedition.say(reason),
            }
        }
        Action::BindRunes(word) => {
            let message = match world.adventure.bind_runes(word) {
                Ok(message) | Err(message) => message,
            };
            world.expedition.say(message);
        }
        Action::InscribeWand(deck) => {
            if let Err(reason) = world.adventure.inscribe_wand(deck) {
                world.expedition.say(reason);
            }
        }
        Action::SetWandMode(mode) => {
            if mode <= 3 && !super::adventure::wands::is_grimoire(world.adventure.loadout.mode) {
                world.adventure.loadout.mode = mode;
            }
        }
        Action::Wand => {
            if at_bench(world, player)
                && world.adventure.wand < 3
                && world
                    .expedition
                    .pay(super::adventure::wand_recipe(world.adventure.wand))
            {
                world.adventure.wand += 1;
                let tier = world.adventure.wand;
                let learned = world.adventure.grant_upgrade_spells(tier);
                let log = world.adventure.spell_log;
                super::adventure::wands::seed_unlocked_slots_known(
                    &mut world.adventure.loadout,
                    tier,
                    &|id| log.grants(id),
                );
                if !learned.is_empty() {
                    let names: Vec<_> = learned
                        .iter()
                        .map(|&id| super::adventure::spell_name(id))
                        .collect();
                    world
                        .expedition
                        .say(format!("Spells discovered: {}.", names.join(", ")));
                }
                world.expedition.say("Wand ready. Arrange spells in Gear. Hold R to cast; T skips to the next slot. Upgrades add slots and shorten recharge.");
            } else {
                world
                    .expedition
                    .say("Use a nearby workbench with the wand ingredients shown in E.");
            }
        }
        Action::ToggleSide(p, side) => {
            if !near(world, p, player) {
                world.expedition.say("Move within 7 metres of the conduit.");
                return None;
            }
            sides::toggle_side(world, p, side);
        }
        Action::SetFace(p, face, role) => {
            if !near(world, p, player) {
                world.expedition.say("Move within 7 metres of the machine.");
                return None;
            }
            sides::set_face(world, p, face, role);
        }
        Action::CleanPollution(p) => { industry::clean(world, p, player); }
        Action::InstallMithril(p) => {
            if world.ca_view.is_some() || !world.rules.mode.interacts()
                || world.adventure.is_dead() || !near(world, p, player) {
                return None;
            }
            if !world.factory.nodes.get(&p).is_some_and(|n| {
                n.kind == Kind::Battery && power::accepts_mithril(n.upgrade)
            }) {
                world.expedition.say("Upgrade to Bronze Cells");
                return None;
            }
            if super::orbital::cargo::install_cell(world) {
                world.factory.nodes.get_mut(&p).unwrap().upgrade = power::MITHRIL_TIER;
                world.expedition.say("Mithril Cell Installed · 64 kWh");
            } else {
                world.expedition.say("Orbital Mithril Delivery Required");
            }
        }
        Action::Load(p)
        | Action::Collect(p)
        | Action::BufferMove(p, _, _, _)
        | Action::QuickStack(p)
        | Action::Toggle(p)
        | Action::SetRecipe(p, _)
        | Action::SetFilter(p, _)
        | Action::UpgradeMachine(p)
        | Action::SetTarget(p, _)
        | Action::SetQuarryDirection(p, _)
        | Action::ConfigureQuarry(p, _)
        | Action::Paint(p)
        | Action::SetPlacer(p, _)
        | Action::FlushSediment(p)
        | Action::PackWaste(p)
        | Action::RepairGas(p)
        | Action::VentGas(p)
        | Action::GasOutlet(p, _, _)
        | Action::FillFuelCell(p)
        | Action::Drain(p) => {
            if !near(world, p, player) {
                world.expedition.say("Move within 7 metres of the machine.");
                return None;
            }
            let cell_size = step(world);
            if let Some(n) = world.factory.nodes.get_mut(&p) {
                match action {
                    Action::RepairGas(_) if n.ruptured => {
                        if world.rules.mode.creative_tools() || world.expedition.pay(&crate::world::industry::config::CONFIG.repair_cost) {n.ruptured=false;n.gas_vent=false;n.status="Ready";}
                        else {world.expedition.say("Needs repair materials");}
                    }
                    Action::PackWaste(_) => {
                        let packed = industry::pack_waste(n, &mut world.inventory);
                        if world.rules.systems.enabled("radiation_decay") {
                            crate::world::industry::radiation::pack(&mut world.industry.radiation, p, packed);
                        }
                    }
                    Action::Paint(_) if world.rules.systems.enabled("automation") => {
                        let sample = match world.inventory.offhand.as_ref().map(|s| s.item) {
                            Some(super::inventory::Item::Block(b)) if paintable(b) => Some(b),
                            None => None,
                            Some(_) => {
                                world.expedition.say("Invalid Facade Block");
                                return None;
                            }
                        };
                        n.skin = sample;
                        super::block_light::relight_bounds(world, p, p);
                        world.expedition.say(sample.map_or_else(
                            || "Facade Cleared".to_string(),
                            |b| format!("Facade: {}", b.display_name()),
                        ));
                    }
                    Action::VentGas(_) if industry::port(n.kind) => {
                        n.gas_vent = n.ruptured || !n.gas_vent;
                    }
                    Action::GasOutlet(_, side, species)
                        if industry::port(n.kind) && side <= 6 && usize::from(species) <= SPECIES =>
                    {
                        n.gas_vent_side = side;
                        n.gas_vent_species = species;
                    }
                    Action::FillFuelCell(_) if n.kind == Kind::GasTank || industry::processor(n) => {
                        if let Err(message) = industry::fill_fuel_cell(n, &mut world.inventory) {
                            world.expedition.say(message);
                        }
                    }
                    Action::SetRecipe(_, _) if fuel_order::is_batch(n)
                        || stock_order::read(n.kind, n.mode, n.target).is_some() => {
                        world.expedition.say("Clear Production Order First");
                    }
                    Action::SetRecipe(_, mode) if n.kind == Kind::Assembler
                        && mode == assembler::STEP_CRAFTER
                        && !world.rules.systems.enabled("autocraft") => {}
                    Action::SetRecipe(_, mode)
                        if (n.kind == Kind::Furnace && (9..12).contains(&mode))
                            || (mode as usize) < n.kind.modes().len() =>
                    {
                        if n.kind == Kind::Generator && n.mode != mode && n.burn > 0 {
                            world.expedition.say("Finish burning the current fuel before switching modes.");
                            return None;
                        }
                        if n.kind == Kind::Storage && n.mode != mode
                            && (bin::is_bin(n) || mode == bin::MODE
                                || deployer::is(n) || mode == deployer::MODE
                                || mode == bin_network::MODE)
                        {
                            if n.bin_stock.is_some() || n.input.iter().any(|&v| v != 0)
                                || world.factory.reserved.keys().any(|(dest, _)| *dest == p)
                                || world.caches.iter().enumerate().any(|(id, cache)| {
                                    cache.cells == [p] && (cache.slots.iter().any(Option::is_some)
                                        || world.inventory.container.as_ref().is_some_and(|(open, slots)| {
                                            *open == id && slots.iter().any(Option::is_some)
                                        }))
                                })
                            {
                                world.expedition.say("Storage Occupied");
                                return None;
                            }
                            if world.inventory.container.as_ref().is_some_and(|(id, _)| {
                                world.caches.get(*id).is_some_and(|cache| cache.cells == [p])
                            }) {
                                world.inventory.container = None;
                            }
                            n.filter = None;
                            n.target = 0;
                            n.work_clock = 0.0;
                        }
                        let footprint_changed = n.kind.excavates() && n.mode != mode;
                        if placer::sluice(n) {
                            if n.mode == mode { return None; }
                            n.placer.cancel_batch();
                        }
                        if n.kind == Kind::Furnace && mode >= 9 {
                            n.mode = 0;
                            n.recipe = Some(mode as usize);
                        } else if matches!(n.kind, Kind::CokeOven | Kind::BlastFurnace)
                            && n.recipe.is_some()
                        {
                            // The charge is already in the hearth.
                            world
                                .expedition
                                .say("Wait for the current batch before changing the recipe.");
                            return None;
                        } else {
                            if n.kind == Kind::Generator && n.mode != mode
                                && n.mode == super::adventure::hedrons::TAP_MODE
                            {
                                n.target = 0;
                            }
                            n.mode = mode;
                            n.recipe = None;
                        }
                        // Mode switches retain heat and paid assembler work.
                        if !matches!(n.kind, Kind::Generator | Kind::Battery | Kind::Assembler) {
                            n.progress = 0;
                        }
                        // The cursor indexes a footprint that the mode just changed.
                        if footprint_changed {
                            n.excavation = 0;
                        }
                        if n.kind == Kind::Storage && n.mode == 2 && n.filter.is_none() {
                            n.filter = n
                                .input
                                .iter()
                                .enumerate()
                                .filter(|(_, count)| **count > 0)
                                .max_by_key(|(_, count)| *count)
                                .map(|(i, _)| i);
                        }
                    }
                    Action::BufferMove(_, item, amount, deposit)
                        if n.kind != Kind::Feeder && item < RESOURCE_COUNT =>
                    {
                        use super::inventory::resources;
                        if deposit {
                            if n.accepts(item) {
                                let reserved = world.factory.reserved.get(&(p, item)).copied().unwrap_or(0);
                                let room = CAPACITY.saturating_sub(n.input[item].saturating_add(reserved));
                                let moved =
                                    amount.min(room).min(world.expedition.resources[item]);
                                if moved > 0 && resources::exchange(&mut world.inventory, &[(item, moved)], &[]) {
                                    n.input[item] += moved;
                                    if n.kind == Kind::Storage && n.mode == 2 && n.filter.is_none() {
                                        n.filter = Some(item);
                                    }
                                }
                            } else {
                                world
                                    .expedition
                                    .say("Input does not accept this item");
                            }
                        } else {
                            let moved = resources::collect(&mut world.inventory, item, amount.min(n.input[item]));
                            n.input[item] -= moved;
                            if n.kind == Kind::Storage && n.mode == 2 && n.input.iter().all(|count| *count == 0) {
                                n.filter = None;
                            }
                        }
                        world.sync_from_inventory();
                        return None;
                    }
                    Action::SetFilter(_, filter)
                        if matches!(n.kind, Kind::Feeder | Kind::Storage | Kind::Pipe | Kind::MiningDrill | Kind::Quarry)
                            && filter.is_none_or(|i| i < RESOURCE_COUNT) =>
                    {
                        n.filter = filter
                    }
                    Action::SetPlacer(_, enabled) if n.kind == Kind::Quarry => {
                        if n.placer.enabled != enabled {
                            n.placer.enabled = enabled;
                            n.excavation = 0;
                        }
                    }
                    Action::FlushSediment(_) if matches!(n.kind, Kind::Quarry | Kind::Washer)
                        && !n.enabled =>
                    {
                        if !placer::flush(n, cell_size) {
                            world.expedition.say("Output Full");
                        }
                    }
                    Action::SetQuarryDirection(_, direction) if n.kind == Kind::Quarry => {
                        if let Some(&(_, facing)) = quarry::DIRECTIONS.get(direction as usize)
                            && facing != n.facing
                        {
                            n.facing = facing;
                            n.excavation = 0;
                            n.work_clock = 0.0;
                            n.enabled = false;
                        }
                    }
                    Action::ConfigureQuarry(_, settings) if n.kind == Kind::Quarry && settings.valid() => {
                        let old = n.quarry;
                        n.quarry = settings;
                        if (old.width, old.length, old.shape) != (settings.width, settings.length, settings.shape) {
                            n.excavation = 0;
                            n.work_clock = 0.0;
                            n.enabled = false;
                        }
                    }
                    Action::SetTarget(_, target) => match n.kind {
                        Kind::Storage if bin::is_bin(n) && target <= 1 => {
                            bin::set_eject(n, target == 1);
                        }
                        _ if target == 0 && stock_order::read(n.kind, n.mode, n.target).is_some() => {
                            n.target = 0;
                            n.enabled = false;
                            world.expedition.say("Reserve Cleared · Machine Paused");
                        }
                        _ if stock_order::read(n.kind, n.mode, target).is_some() => {
                            if fuel_order::is_batch(n) && n.target > 1 {
                                world.expedition.say("Clear Fuel Request First");
                            } else {
                                n.target = target;
                                n.enabled = true;
                                world.expedition.say("Stock Reserve Set");
                            }
                        }
                        Kind::Cultivator if target == 0 => {
                            if n.target != 0 {
                                n.target = 0;
                                n.enabled = false;
                                world.expedition.say("Fuel Request Cleared");
                            }
                        }
                        Kind::Cultivator if fuel_order::valid_request(target) => {
                            if n.target > 1 || n.recipe.is_some() || n.progress != 0
                                || n.output[ETHANOL] != 0
                                || world.factory.packets.iter().any(|packet| packet.src == p && packet.item == ETHANOL)
                            {
                                world.expedition.say("Fermenter Busy");
                            } else {
                                n.mode = fuel_order::MODE;
                                n.target = target;
                                n.enabled = true;
                                world.expedition.say("Fuel Requested");
                            }
                        }
                        Kind::Assembler
                            if target as usize <= assembler::recipe_count()
                                && (target == 0
                                    || assembler::automatable(
                                        &super::inventory::all_recipes()[target as usize - 1],
                                    )) =>
                        {
                            if n.target != target && n.stock == 0 && n.output.iter().all(|v| *v == 0) {
                                n.target = target;
                                n.progress = 0;
                            } else if n.target != target {
                                world.expedition.say("Collect or route the current output before changing the assembler recipe.");
                            }
                        }
                        Kind::Battery if target <= power::battery_rate(n.upgrade) => {
                            n.target = target;
                        }
                        Kind::Generator if n.mode == super::adventure::hedrons::TAP_MODE
                            && target <= super::adventure::hedrons::TAP_RATING =>
                        {
                            n.target = target;
                        }
                        k if k.excavates() && target <= quarry::MAX_DEPTH_M as u32 => {
                            n.target = target;
                        }
                        _ => {}
                    },
                    Action::UpgradeMachine(_) if n.kind == Kind::Cable && n.upgrade < 2 => {
                        // Upgrade the whole connected line of this tier, one
                        // piece at a time while materials last.
                        let tier = n.upgrade;
                        let size = step(world);
                        let mut line = vec![p];
                        let mut seen = HashSet::from([p]);
                        let mut k = 0;
                        while k < line.len() {
                            let c = line[k];
                            k += 1;
                            for d in DIRS {
                                let q = c + d * size;
                                if world.factory.nodes.get(&q).is_some_and(|o| {
                                    o.kind == Kind::Cable && o.upgrade == tier
                                }) && seen.insert(q)
                                {
                                    line.push(q);
                                }
                            }
                        }
                        let cost = Kind::Cable.upgrade_cost(tier);
                        let mut done = 0;
                        for c in &line {
                            if !world.expedition.pay(cost) {
                                break;
                            }
                            world.factory.nodes.get_mut(c).unwrap().upgrade = tier + 1;
                            done += 1;
                        }
                        world.factory.topology = false;
                        world.expedition.say(format!(
                            "{done} of {} cable pieces upgraded to {} ({}).",
                            line.len(),
                            power::cable_tier_name(tier + 1),
                            power::fmt_power(power::cable_capacity(tier + 1) as f64)
                        ));
                        world.reconcile_legacy_to_inventory();
                        world.sync_from_inventory();
                        return None;
                    }
                    Action::UpgradeMachine(_) if n.kind.upgradable()
                        && if n.kind == Kind::Storage {
                            bin::is_bin(n) && n.upgrade < bin::MAX_TIER
                        } else { n.upgrade < 2 } => {
                        if world.expedition.pay(n.kind.upgrade_cost(n.upgrade)) {
                            n.upgrade += 1;
                            if n.kind == Kind::Battery {
                                world.expedition.say(format!(
                                    "Cells replaced: {} · {} at up to {}.",
                                    power::battery_tier_name(n.upgrade),
                                    power::fmt_energy(power::battery_capacity(n.upgrade) as f64),
                                    power::fmt_power(power::battery_rate(n.upgrade) as f64)
                                ));
                            } else if bin::is_bin(n) {
                                world.expedition.say(format!(
                                    "{} · Capacity {}",
                                    bin::name(n.upgrade), bin::capacity(n.upgrade)
                                ));
                            } else if n.kind == Kind::GasTank {
                                world.expedition.say(format!(
                                    "Tank reinforced: {} · holds {:.0} g.",
                                    industry::tank_tier_name(n.upgrade),
                                    industry::gas_capacity(n) as f32 / 1000.0
                                ));
                            } else {
                                world.expedition.say("Drive upgraded: faster processing with proportionally higher power demand.");
                            }
                        } else {
                            world.expedition.say("Missing drive upgrade ingredients.");
                        }
                    }
                    Action::Drain(_) if n.kind == Kind::GasGenerator => {
                        if let Err(message) = industry::turbine::bottle(n, &mut world.inventory) {
                            world.expedition.say(message);
                        }
                    }
                    Action::Drain(_) if n.water == 0 && n.separator_water_mg > 0 => {
                        if industry::replace_bucket(&mut world.inventory, 0, n.separator_water_mg) {
                            n.separator_water_mg = 0;
                            n.status = "Drained";
                        } else {
                            world.expedition.say("Needs an empty bucket for the remaining water");
                        }
                    }
                    Action::Drain(_) if n.kind.water_port() => {
                        n.draining = !n.draining;
                        n.enabled = false;
                    }
                    Action::Toggle(_) => {
                        n.enabled = !n.enabled;
                        n.draining = false;
                        if n.kind.tower_tier().is_some() {
                            world.factory.topology = false;
                        }
                    }
                    Action::Load(_) | Action::Collect(_) if deployer::is(n) => {
                        let load = matches!(action, Action::Load(_));
                        if let Some(mut node) = world.factory.nodes.remove(&p) {
                            if load { deployer::load(world, &mut node) } else { deployer::collect(world, &mut node) }
                            world.factory.nodes.insert(p, node);
                        }
                        return None;
                    }
                    Action::Load(_) if bin::is_bin(n) => {
                        if let Some(slot) = world.inventory.hotbar.get_mut(world.adventure.hand_slot) {
                            bin::deposit_held(n, slot);
                        }
                        world.sync_from_inventory();
                        return None;
                    }
                    Action::Load(_) => {
                        let mut reserved = [0; RESOURCE_COUNT];
                        for i in 0..RESOURCE_COUNT {
                            if !n.accepts(i) {
                                continue;
                            }
                            let dst = if n.kind == Kind::Feeder {
                                &mut n.output[i]
                            } else {
                                &mut n.input[i]
                            };
                            let incoming = if n.kind == Kind::Feeder { 0 } else {
                                world.factory.reserved.get(&(p, i)).copied().unwrap_or(0)
                            };
                            reserved[i] = incoming;
                            let amount = world.expedition.resources[i]
                                .min(CAPACITY.saturating_sub(dst.saturating_add(incoming)));
                            world.expedition.resources[i] -= amount;
                            *dst += amount;
                        }
                        blocks::load(&mut world.inventory, n, cell_size, &reserved);
                        world.expedition.say("Loaded matching supplies. Item pipes feed connected machines automatically.");
                    }
                    Action::Collect(_) if bin::is_bin(n) => {
                        if let Some(stack) = n.bin_stock {
                            let count = stack.count.min(world.inventory.stack_limit(stack.item));
                            let (moved, _) = world.inventory.try_insert_pack_first(
                                super::inventory::ItemStack::new(stack.item, count)
                            );
                            bin::remove(n, moved);
                        }
                        world.sync_from_inventory();
                        return None;
                    }
                    Action::Collect(_) if n.kind == Kind::Assembler && n.stock > 0 => {
                        if let Some(item) = assembler::stock_item(n) {
                            let (count, _) = world.inventory.try_insert(super::inventory::ItemStack::new(
                                item, n.stock));
                            n.stock -= count;
                            world.expedition.say(format!("Collected {count} × {}.", item.name()));
                        }
                    }
                    Action::Collect(_) if n.kind == Kind::Cultivator && n.target > 1 => {
                        world.expedition.say("Fuel Request Active · Collect From Storage");
                    }
                    Action::Collect(_) => {
                        // Collect also unloads inputs. Pausing first lets the player safely reconfigure a line.
                        for i in 0..RESOURCE_COUNT {
                            for src in [&mut n.input[i], &mut n.output[i]] {
                                let amount = super::inventory::resources::collect(
                                    &mut world.inventory, i,
                                    (*src).min(64_000_000 - world.expedition.resources[i]));
                                world.expedition.resources[i] += amount;
                                *src -= amount;
                            }
                        }
                        blocks::collect(&mut world.inventory, n);
                        world.expedition.say("Collected what fits. Remaining supplies stay in the machine.");
                    }
                    Action::QuickStack(_) => {
                        let reserved = &world.factory.reserved;
                        quick_stack::quick_stack_reserved(n, &mut world.inventory, &mut world.expedition.resources,
                            |i| reserved.get(&(p, i)).copied().unwrap_or(0));
                    }
                    _ => {}
                }
            }
        }
    }
    if let (Action::QuickStack(start) | Action::Collect(start)) = action
        && world.rules.systems.enabled("automation")
    {
        let collect = matches!(action, Action::Collect(_));
        // Mass action: continue through every storage touching the chain (bounded).
        let size = step(world);
        let mut seen = vec![start];
        let mut i = 0;
        while i < seen.len() && seen.len() < 64 {
            let at = seen[i];
            i += 1;
            for d in DIRS {
                let q = at + d * size;
                if !seen.contains(&q)
                    && world.factory.nodes.get(&q).is_some_and(|n| n.kind == Kind::Storage)
                {
                    seen.push(q);
                }
            }
        }
        if seen.len() > 1 {
            let more = if seen.len() >= 64 { " (limit reached; repeat from the far end)" } else { "" };
            world.expedition.say(format!("Applied to {} connected storage nodes{more}.", seen.len() - 1));
        }
        for &q in seen.iter().skip(1) {
            let reserved = &world.factory.reserved;
            if collect {
                if let Some(n) = world.factory.nodes.get_mut(&q) {
                    for i in 0..RESOURCE_COUNT {
                        let held = n.output[i].saturating_sub(reserved.get(&(q, i)).copied().unwrap_or(0));
                        let amount = super::inventory::resources::collect(
                            &mut world.inventory, i,
                            held.min(64_000_000 - world.expedition.resources[i]));
                        world.expedition.resources[i] += amount;
                        n.output[i] -= amount;
                        let amount = super::inventory::resources::collect(
                            &mut world.inventory, i,
                            n.input[i].min(64_000_000 - world.expedition.resources[i]));
                        world.expedition.resources[i] += amount;
                        n.input[i] -= amount;
                    }
                    blocks::collect(&mut world.inventory, n);
                }
            } else if let Some(n) = world.factory.nodes.get_mut(&q) {
                quick_stack::quick_stack_reserved(n, &mut world.inventory, &mut world.expedition.resources,
                    |i| reserved.get(&(q, i)).copied().unwrap_or(0));
            }
        }
    }
    world.reconcile_legacy_to_inventory();
    world.sync_from_inventory();
    None
}

/// Returns true for every factory placement request, including a rejected one.
pub(crate) fn foundation_clear(world: &World, p: IVec3, size: i32, player: &crate::player::Player) -> bool {
    let cfg = world.sample_config();
    if p.y < cfg.min_world_y() || p.y + size > cfg.max_world_y() || world.factory.nodes.contains_key(&p) {
        return false;
    }
    let (lo, hi) = super::player_aabb(player.pos, world.voxel_scale, player.scale, player.crouch_t);
    let a = p.as_vec3();
    let z = a + Vec3::splat(size as f32);
    !(lo.cmplt(z) & hi.cmpgt(a)).all() && cells(p, size).into_iter().all(|c| {
        world.get(c) == B::Air && !super::orbital::cargo::security::protected(world, c)
    })
}

pub fn place(
    world: &mut World,
    cell: IVec3,
    b: B,
    player: &crate::player::Player,
    held: Option<super::inventory::Item>,
    blocks: &mut HashSet<IVec3>,
    chunks: &mut HashSet<IVec3>,
) -> bool {
    let Some(kind) = Kind::from_block(b) else {
        return false;
    };
    let size = step(world);
    let p = anchor(cell, size);
    if world.factory.nodes.contains_key(&p) {
        // Shared space: a different conduit kind rides in an occupied conduit cell.
        if world.rules.systems.enabled("signal_network") && size == 1 {
            let item = super::inventory::Item::Block(kind.block());
            if world.inventory.count_item(item) > 0
                && world.factory.add_rider(p, kind)
                && !world.inventory.remove_item(item, 1)
            {
                world.factory.remove_rider(p);
            } else {
                world.sync_from_inventory();
            }
        }
        return true;
    }
    // Access: with `machine_place` set in assets/security.ron, a role that rule does not
    // admit places no machine. Unset (the default), every role places as before.
    let security = crate::local_commands::security_table();
    if let Some(rule) = security.place_rule() {
        let role = world.access_roster.role_of(&engine_net::security::LOCAL_PEER);
        if !security.may_place(role, &world.access_log) {
            world.expedition.say(format!("{}: Refused.", rule.label));
            return true;
        }
    }
    let portable = held.and_then(|i| match i {
        super::inventory::Item::PowerKit(k) if k.kind == kind && world.inventory.count_item(i) > 0 => Some(k),
        _ => None,
    });
    let item = portable.map(super::inventory::Item::PowerKit)
        .unwrap_or(super::inventory::Item::Block(kind.block()));
    let nodes = &world.factory.nodes;
    if nodes.len() >= MAX_ASSEMBLIES {
        world.expedition.say(format!("Factory assembly limit reached ({MAX_ASSEMBLIES})."));
        return true;
    }
    if !kind.structural() && nodes.len() >= MAX_MACHINERY
        && nodes.values().filter(|node| !node.kind.structural()).count() >= MAX_MACHINERY
    {
        world.expedition.say(format!("Factory machinery and conduit limit reached ({MAX_MACHINERY})."));
        return true;
    }
    if world.inventory.count_item(item) == 0 {
        world.expedition.say("No crafted kit available.");
        return true;
    }
    let body = cells(p, size);
    let cfg = world.sample_config();
    if p.y < cfg.min_world_y() || p.y + size > cfg.max_world_y() {
        world
            .expedition
            .say("Assembly exceeds the world's vertical bounds.");
        return true;
    }
    if !foundation_clear(world, p, size, player) {
        world
            .expedition
            .say("Assembly needs a clear 1 × 1 × 1 metre space outside your body.");
        return true;
    }
    let mut edits: Vec<_> = body.iter().map(|c| (*c, b)).collect();
    world.set_many(&edits);
    if body.iter().any(|c| world.get(*c) != b) || !world.inventory.remove_item(item, 1) {
        // Clear any partial casing. The kit is paid only for a completed assembly.
        edits.retain(|(c, _)| world.get(*c) == b);
        for (_, block) in &mut edits {
            *block = B::Air;
        }
        world.set_many(&edits);
        world
            .expedition
            .say("Assembly could not be placed; kit retained.");
        return true;
    }
    world.sync_from_inventory();
    let mut node = portable.map_or_else(|| Node::new(kind), |k| k.node());
    if kind == Kind::Storage {
        let delta = player.pos - (p.as_vec3() + Vec3::splat(size as f32 * 0.5));
        node.facing = bin::FACES.into_iter().max_by(|a, b| {
            a.as_vec3().dot(delta).total_cmp(&b.as_vec3().dot(delta))
        }).unwrap_or(IVec3::NEG_Z);
    } else if kind == Kind::Quarry {
        node.facing = quarry::placement_facing(p, size, player.pos);
    }
    world.factory.nodes.insert(p, node);
    world.factory.form_matrices(size);
    world.factory.topology = false;
    // GAME_DESIGN §6.3: the casing still places in a magic-only world, but the
    // player learns once, at placement, that its powered work never runs.
    if (kind.powered() || kind.stores_power())
        && world.rules.systems.discipline() == super::systems::Discipline::MagicOnly
    {
        world.expedition.say("Powered machines do not run in this world.");
    }
    for c in body {
        blocks.insert(c);
        mark_chunk_and_neighbors_dirty(chunks, c);
    }
    true
}

pub fn dismantle(
    world: &mut World,
    cell: IVec3,
    blocks: &mut HashSet<IVec3>,
    chunks: &mut HashSet<IVec3>,
) -> bool {
    let size = step(world);
    let p = anchor(cell, size);
    if !world.factory.nodes.contains_key(&p) { return false; }
    // Access: with `machine_dismantle` set in assets/security.ron, a role that rule does
    // not admit dismantles no machine. Unset (the default), every role does as before.
    let security = crate::local_commands::security_table();
    if let Some(rule) = security.dismantle_rule() {
        let role = world.access_roster.role_of(&engine_net::security::LOCAL_PEER);
        if !security.may_dismantle(role, &world.access_log) {
            world.expedition.say(format!("{}: Refused.", rule.label));
            return true;
        }
    }
    super::containers::flush(world);
    let cache_id = world.caches.iter().position(|c| c.cells == [p]);
    // Publish charge to individual cells before any topology edit. Removing a
    // port cannot remove the pool, and removing a cell takes only its charge.
    world.factory.scatter_matrix_energy();
    world.factory.topology = false;
    let Some(node) = world.factory.nodes.remove(&p) else {
        return false;
    };
    world.factory.prune_riders();
    if node.ruptured || node.exhaust.iter().chain(&node.residue).any(|&v| v > 0) {
        world.factory.nodes.insert(p, node);
        world.expedition.say("Vent gas, pack waste and repair before dismantling.");
        return true;
    }
    if node.water > 0 || node.separator_water_mg > 0 {
        world.factory.nodes.insert(p, node);
        world.factory.form_matrices(size);
        world
            .expedition
            .say("Drain this assembly from its machine panel before packing it up.");
        return true;
    }
    if node.placer.has_feed() {
        world.factory.nodes.insert(p, node);
        world.factory.form_matrices(size);
        world.expedition.say("Sediment Buffer Occupied");
        return true;
    }
    if node.kind == Kind::InductionCell && node.energy > induction::CELL_CAPACITY {
        world.factory.nodes.insert(p, node);
        world.factory.form_matrices(size);
        world.expedition.say("Restore matrix capacity before packing this cell: excess legacy charge is held offline.");
        return true;
    }
    let portable = match portable::PowerKit::from_node(&node) {
        Ok(kit) => kit,
        Err(error) => {
            world.factory.nodes.insert(p, node);
            world.factory.form_matrices(size);
            world.expedition.say(error.to_string());
            return true;
        }
    };
    use super::inventory::{Item, ItemStack};
    let mut inventory = world.inventory.clone();
    let item = portable.map(Item::PowerKit).unwrap_or(Item::Block(node.kind.block()));
    let mut fits = inventory.try_insert(ItemStack::new(item, 1)).1 == 0;
    if let Some(stock) = node.bin_stock {
        fits &= inventory.try_insert(stock).1 == 0;
    }
    if let Some(id) = cache_id {
        for stack in world.caches[id].slots.into_iter().flatten() {
            fits &= inventory.try_insert(stack).1 == 0;
        }
    }
    if let Some(order) = world.factory.chips.production.orders.iter().find(|o| o.site == (p.x, p.y, p.z)) {
        fits &= inventory.try_insert(ItemStack::new(Item::Block(B::Sand), order.sand)).1 == 0;
    }
    if let Some(item) = assembler::stock_item(&node)
        && node.stock > 0 {
            fits &= inventory.try_insert(ItemStack { item, count: node.stock }).1 == 0;
        }
    if let Some(cast) = super::smeltery::installed_cast(&node) {
        fits &= inventory.try_insert(ItemStack::new(cast, 1)).1 == 0;
    }
    fits &= blocks::refund_fits(&mut inventory, &node);
    let mut refunds = std::array::from_fn::<_, RESOURCE_COUNT, _>(|i| node.input[i] + node.output[i]);
    // A departed shipment no longer needs its source, but packing its receiver
    // or any pipe on its route must reclaim it before the inventory can change.
    let interrupted = |packet: &transit::Packet| {
        packet.dst == p || packet.path.iter().skip(1)
            .take(packet.path.len().saturating_sub(2)).any(|cell| *cell == p)
    };
    let shipments: Vec<_> = world.factory.packets.iter().filter(|packet| interrupted(packet))
        .map(|packet| (packet.dst, packet.item, packet.amount)).collect();
    for &(_, item, amount) in &shipments {
        refunds[item] += amount;
    }
    for level in 0..if portable.is_some() { 0 } else { node.upgrade } {
        for &(i, n) in node.kind.upgrade_cost(level) { refunds[i] += n; }
    }
    // Hearth inputs are reserved at batch start, unlike electrical processors.
    if matches!(node.kind, Kind::CokeOven | Kind::BlastFurnace)
        && let Some(process) = node.process() {
        for (i, n) in process.inputs { refunds[i] += n; }
        if let Some((material, count)) = process.block_cost(size) {
            fits &= inventory.try_insert(ItemStack::new(material.item(), count)).1 == 0;
        }
    }
    for (i, amount) in refunds.into_iter().enumerate() {
        let total = amount + inventory.resource_remainders[i];
        if total >= 64 {
            fits &= inventory.try_insert(ItemStack { item: Item::Resource(i as u8), count: total / 64 }).1 == 0;
        }
        inventory.resource_remainders[i] = total % 64;
    }
    if !fits {
        world.factory.nodes.insert(p, node);
        world.factory.form_matrices(size);
        world.expedition.say("Make room for the assembly and all its contents before packing it up.");
        return true;
    }
    let body = cells(p, size);
    world.set_many(&body.iter().map(|c| (*c, B::Air)).collect::<Vec<_>>());
    if body.iter().any(|c| world.get(*c) != B::Air) {
        world.factory.nodes.insert(p, node);
        world.factory.form_matrices(size);
        return true;
    }
    // Commit packet ownership only after every capacity and world-edit check.
    // Failed pickup must keep both the shipments and their reservations live.
    world.factory.packets.retain(|packet| !interrupted(packet));
    for (dst, item, amount) in shipments {
        world.factory.release(dst, item, amount);
    }
    world.inventory = inventory;
    // The removed machine's facade skin no longer emits light.
    if let (Some(lo), Some(hi)) = (
        body.iter().copied().reduce(|a, b| a.min(b)),
        body.iter().copied().reduce(|a, b| a.max(b)),
    ) {
        super::block_light::relight_bounds(world, lo, hi);
    }
    if let Some(id) = cache_id {
        world.caches[id].slots = [None; super::containers::SLOTS];
        if world.inventory.container.as_ref().is_some_and(|(active, _)| *active == id) { world.inventory.container = None; }
    }
    world.sync_from_inventory();
    std::sync::Arc::make_mut(&mut world.factory.chips.production).orders.retain(|o| o.site != (p.x, p.y, p.z));
    world.factory.chips.remove(p);
    world.factory.topology = false;
    world.factory.form_matrices(size);
    if world.factory.focus == Some(p) {
        world.factory.focus = None;
    }
    for c in body {
        blocks.insert(c);
        mark_chunk_and_neighbors_dirty(chunks, c);
    }
    world
        .expedition
        .say(if portable.is_some() { "Packed assembly with its charge, upgrades and settings." }
            else { "Recovered assembly and contents." });
    true
}

impl Factory {
    /// Habitat ports share crate acceptance and in-flight capacity reservations.
    pub(crate) fn habitat_exchange(&mut self, p: IVec3, resource: usize, feed: &mut u32, output: &mut u32, capacity: u32) {
        let accepts = self.container_takes(p, resource);
        let incoming = self.reserved.get(&(p, resource)).copied().unwrap_or(0);
        let Some(node) = self.nodes.get_mut(&p) else { return; };
        if node.kind != Kind::Storage || !node.enabled { return; }
        let moved = 64.min(capacity.saturating_sub(*feed)).min(node.input[13]);
        node.input[13] -= moved;
        *feed += moved;
        if accepts {
            let room = CAPACITY.saturating_sub(node.input[resource].saturating_add(incoming));
            let moved = (*output).min(room);
            node.input[resource] += moved;
            *output -= moved;
            if moved > 0 && node.mode == 2 && node.filter.is_none() { node.filter = Some(resource); }
        }
    }
    #[cfg(test)]
    fn networks(&self, conduit: Kind, size: i32) -> Vec<Network> {
        let starts = self.nodes.iter().filter_map(|(&p, n)| (n.kind == conduit).then_some(p)).collect();
        self.networks_from(conduit, size, starts, |_, _| true)
    }

    fn power_networks(&self, size: i32, clear: impl FnMut(IVec3, IVec3) -> bool) -> Vec<Network> {
        let starts = self.nodes.iter().filter_map(|(&p, n)| {
            (n.kind == Kind::Cable || (n.enabled && n.kind.tower_tier().is_some())).then_some(p)
        }).collect();
        self.networks_from(Kind::Cable, size, starts, clear)
    }

    fn networks_from(&self, conduit: Kind, size: i32, mut starts: Vec<IVec3>,
        mut clear_span: impl FnMut(IVec3, IVec3) -> bool,
    ) -> Vec<Network> {
        let mut visited = HashSet::new();
        let mut nets = Vec::new();
        starts.sort_by_key(|p| (p.x, p.y, p.z));
        let mut towers = transmission::Towers::new(size, starts.iter().copied().filter_map(|p| {
            self.nodes[&p].kind.tower_tier().map(|tier| (p, tier))
        }));
        let mut tower_ports = towers.assign_ports(self);
        for p in starts {
            if !visited.insert(p) {
                continue;
            }
            // Cables of different tiers do not join: a transformer bridges them.
            let tier = if conduit == Kind::Cable {
                self.nodes[&p].kind.tower_tier().unwrap_or(self.nodes[&p].upgrade)
            } else { 0 };
            let mut queue = VecDeque::from([p]);
            let mut ports = HashSet::new();
            let mut conduits = Vec::new();
            let mut closed = HashSet::new();
            let mut no_extract = HashSet::new();
            let mut no_insert = HashSet::new();
            let mut overhead = Vec::new();
            let mut coverage = crate::fast_hash::FastMap::default();
            while let Some(p) = queue.pop_front() {
                conduits.push(p);
                let tower = self.nodes[&p].kind.tower_tier().is_some();
                if tower {
                    if let Some(mut attached) = tower_ports.remove(&p) {
                        attached.sort_unstable_by_key(|p| p.to_array());
                        ports.extend(attached.iter().copied());
                        coverage.insert(p, attached);
                    }
                    towers.take_neighbors(p, tier, |q| {
                        if visited.contains(&q) {
                            true
                        } else if clear_span(p, q) {
                            visited.insert(q);
                            overhead.push((p, q));
                            queue.push_back(q);
                            true
                        } else {
                            false
                        }
                    });
                }
                for (side, d) in DIRS.into_iter().enumerate() {
                    let q = p + d * size;
                    if let Some(n) = self.nodes.get(&q) {
                        if n.kind == conduit
                            || (conduit == Kind::Cable && !tower && n.kind.tower_tier().is_some() && n.enabled)
                        {
                            if conduit == Kind::Cable && n.kind.tower_tier().unwrap_or(n.upgrade) != tier {
                                continue;
                            }
                            if !self.link_open(p, side, size) {
                                closed.insert((p, q));
                                continue;
                            }
                            if visited.insert(q) {
                                queue.push_back(q);
                            }
                        } else if !tower && !n.kind.conduit() && ports::accepts(conduit, n.kind)
                            && (conduit != Kind::Cable || residential::accepts_tier(n.kind, tier))
                        {
                            if !self.side_open(p, side) {
                                closed.insert((p, q));
                                continue;
                            }
                            // Item roles follow the machine face the pipe touches.
                            // Cables and fluid pipes ignore them.
                            if conduit == Kind::Pipe {
                                match sides::role(n, side ^ 1) {
                                    sides::Role::Off => {
                                        closed.insert((p, q));
                                    }
                                    sides::Role::In => {
                                        ports.insert(q);
                                        no_extract.insert((p, q));
                                    }
                                    sides::Role::Out => {
                                        ports.insert(q);
                                        no_insert.insert((p, q));
                                    }
                                    sides::Role::Both => {
                                        ports.insert(q);
                                    }
                                }
                            } else {
                                ports.insert(q);
                            }
                        }
                    }
                }
            }
            let mut ports: Vec<_> = ports.into_iter().collect();
            ports.sort_by_key(|p| (p.x, p.y, p.z));
            let mut net = Network::new(ports, conduits);
            net.closed = closed;
            net.no_extract = no_extract;
            net.no_insert = no_insert;
            net.tier = tier;
            net.overhead = overhead;
            net.tower_ports = coverage;
            nets.push(net);
        }
        nets
    }
    /// Fixture step for the headless runner: same body as the test tick, no world coupling.
    pub fn fixture_tick(&mut self, dt: f32, size: i32) {
        let power = (!self.topology).then(|| self.power_networks(size, |_, _| true));
        self.tick_with_power(dt, size, power, |_| None, None);
    }
    #[cfg(test)]
    pub fn tick(&mut self, dt: f32, size: i32) {
        let power = (!self.topology).then(|| self.power_networks(size, |_, _| true));
        self.tick_with_power(dt, size, power, |_| None, None);
    }

    fn tick_with_power(
        &mut self,
        dt: f32,
        size: i32,
        power: Option<Vec<Network>>,
        passive: impl Fn(IVec3) -> Option<(u32, &'static str)>,
        mut xp: Option<&mut u32>,
    ) {
        self.step_controllers((dt * engine_chip::characterize::TICK_HZ as f32).round() as u64);
        for n in self.nodes.values_mut() {
            if n.enabled
                && matches!(
                    n.status,
                    "Processing" | "Generating" | "Coking" | "Smelting" | "Charging" | "Discharging"
                )
            {
                n.phase = (n.phase + dt * (1 + n.upgrade) as f32) % 1000.0;
            }
            if n.activity > 0.0 {
                n.activity = (n.activity - dt * 2.0).max(0.0);
            }
        }
        self.advance_packets(dt);
        let steps = catch_up_steps();
        self.accumulator += dt.clamp(0.0, TICK_SECONDS * steps as f32);
        let mut power = power;
        let mut ran = 0;
        while self.accumulator >= TICK_SECONDS && ran < steps {
            self.accumulator -= TICK_SECONDS;
            ran += 1;
            self.tick_step(power.take(), size, &passive, &mut xp);
        }
        if steps > 1 && self.accumulator >= TICK_SECONDS {
            self.accumulator = self.accumulator.min(TICK_SECONDS);
        }
    }

    /// One fixed factory step.
    fn tick_step(
        &mut self,
        power: Option<Vec<Network>>,
        size: i32,
        passive: &impl Fn(IVec3) -> Option<(u32, &'static str)>,
        xp: &mut Option<&mut u32>,
    ) {
        if let Some(power) = power {
            self.install_power(power);
        }
        if !self.topology {
            let [mut pipes, mut fluids] = [Vec::new(), Vec::new()];
            for (&p, n) in &self.nodes {
                match n.kind {
                    Kind::Pipe => pipes.push(p),
                    Kind::FluidPipe => fluids.push(p),
                    _ => {}
                }
            }
            self.items = self.networks_from(Kind::Pipe, size, pipes, |_, _| true);
            self.fluids = self.networks_from(Kind::FluidPipe, size, fluids, |_, _| true);
            self.item_net.clear();
            self.routes.clear();
            for (ni, net) in self.items.iter().enumerate() {
                for c in &net.conduits {
                    self.item_net.insert(*c, ni);
                }
            }
            self.form_multiblocks(size);
            self.form_matrices(size);
            self.validate_packets();
            self.topology = true;
            self.chips.topology_changed();
        }
        // Buffers before this tick's work; the difference afterwards is what
        // the factory made and used (production statistics).
        let before: Vec<(IVec3, [u32; RESOURCE_COUNT], [u32; RESOURCE_COUNT], u32)> = self
            .nodes
            .iter()
            .filter(|(_, n)| !matches!(n.kind, Kind::Storage | Kind::Feeder)
                && !n.kind.conduit() && !n.kind.structural())
            .map(|(p, n)| (*p, n.input, n.output, n.stock))
            .collect();
        // Neutron geometry: each face-adjacent pile reflects flux back into a core.
        let piles: std::collections::HashMap<IVec3, u32> = if self.pile_geometry {
            self.nodes
                .iter()
                .filter(|(_, n)| pile::is_pile(n))
                .map(|(&p, _)| {
                    let k = DIRS
                        .iter()
                        .filter_map(|d| self.nodes.get(&(p + *d * size)))
                        .filter(|m| pile::is_pile(m) && m.enabled)
                        .map(pile::reflector_weight)
                        .sum::<u32>()
                        // Water held in any other neighbouring machine moderates too.
                        + DIRS
                            .iter()
                            .filter_map(|d| self.nodes.get(&(p + *d * size)))
                            .filter(|m| !pile::is_pile(m) && !m.kind.conduit() && m.water >= 8)
                            // A fuller tank (64+) moderates twice as well.
                            .map(|m| moderator_weight(m.water))
                            .sum::<u32>();
                    (p, k)
                })
                .collect()
        } else {
            Default::default()
        };
        for (&p, n) in self.nodes.iter_mut() {
            n.status = if n.enabled { "Idle" } else { "Paused" };
            n.flow = 0;
            n.cable_trace = None;
            if n.kind == Kind::Generator && !pile::is_pile(n) {
                pile::cool_idle(n);
            }
            if n.enabled && n.kind == Kind::Generator && power::passive_rating(n.mode).is_some() {
                let (rate, idle) = passive(p).unwrap_or((0, "Waiting for world data"));
                let output = rate.min(power::GENERATOR_BUFFER.saturating_sub(n.energy));
                n.energy += output;
                n.flow = output as i32;
                n.status = if output > 0 {
                    "Generating"
                } else if rate > 0 {
                    "Buffer full"
                } else {
                    idle
                };
                continue;
            }
            if industry::boiler::active(n) {
                if n.enabled {
                    if self.chips.allows(p) { industry::boiler::step(n); }
                    else { n.status = "Controller Hold"; }
                }
                continue;
            }
            if industry::compressor::active(n) {
                if n.enabled {
                    if self.chips.allows(p) { industry::compressor::step(n); }
                    else { n.status = "Controller Hold"; }
                }
                continue;
            }
            if industry::magmatic::active(n) {
                if n.enabled {
                    if self.chips.allows(p) { industry::magmatic::step(n); }
                    else { n.status = "Controller Hold"; }
                }
                continue;
            }
            if industry::blocked(n) { n.status = "Exhaust blocked"; continue; }
            if n.kind == Kind::GasGenerator { continue; }
            if !n.enabled || !n.kind.generator() {
                if pile::is_pile(n) {
                    pile::cool_idle(n);
                }
                continue;
            }
            if n.ports_suspended() { n.status = "Port missing"; n.flow = 0; continue; }
            let before = n.energy;
            if pile::is_pile(n) {
                // A controller holding the pile inserts the rods: no fission.
                let outcome = if self.chips.allows(p) { pile::step_adjacent(n, piles.get(&p).copied().unwrap_or(0)) } else { pile::hold(n) };
                n.status = outcome.status();
                n.flow = n.energy.saturating_sub(before) as i32;
                if outcome == pile::Outcome::Meltdown {
                    self.meltdowns.push(p);
                }
                continue;
            }
            let biomass = n.kind == Kind::Generator && n.mode == 2;
            let rate = if biomass {
                power::BIOMASS_RATE
            } else if n.kind == Kind::Generator {
                16
            } else {
                32
            };
            if n.energy <= power::GENERATOR_BUFFER - rate {
                if n.burn == 0 {
                    if biomass {
                        let (fuel, portion, energy) = power::BIOMASS_FUEL;
                        if n.input[fuel] >= portion {
                            n.input[fuel] -= portion;
                            n.burn = energy;
                            n.fuel_resource=fuel as u32;
                        }
                    } else if n.kind == Kind::Generator {
                        // Best fuel first: coke, coal, bio-ethanol, creosote.
                        if let Some(&(fuel, portion, energy)) = power::COMBUSTION_FUELS
                            .iter()
                            .find(|f| n.input[f.0] >= f.1)
                        {
                            n.input[fuel] -= portion;
                            n.burn = energy;
                            n.fuel_resource=fuel as u32;
                        }
                    } else if n.input[13] >= 32 {
                        n.input[13] -= 32;
                        n.burn = 800;
                    }
                }
                let energy = n.burn.min(rate);
                n.burn -= energy;
                n.energy += energy;
                n.flow = energy as i32;
                industry::produce(n, energy);
                n.status = if energy > 0 {
                    "Generating"
                } else {
                    "Needs fuel"
                };
            } else {
                n.status = "Buffer full";
            }
        }
        // Count each generator's committed production once, including isolated
        // generators. Network membership is not a source of fresh energy.
        industry::burn_gas(self);
        let generated = self.nodes.values().filter(|n| n.kind.generator())
            .map(|n| n.flow.max(0) as u32).sum();
        self.stats.power(generated, 0);
        self.run_multiblocks(size);
        if self.energy_hatches {
            self.feed_energy_hatches(size);
        }
        self.distribute_power(size);
        if self.matrix_leak {
            self.leak_matrices();
            self.run_pylon_links();
        }
        self.settle_service();
        self.cable_status(size);
        extraction::route_water(self);
        industry::process_water(self);
        self.cursor = self.cursor.wrapping_add(1);
        let stock_lines = stock_order::lines(self, size);
        self.stock_receivers.clear();
        self.stock_receivers.extend(stock_lines.iter().map(|(&source, line)| (source, line.dest)));
        self.stock_receivers.sort_unstable_by_key(|(source, _)| source.to_array());
        let energy_mark = self.by_base.energy_mark(&self.nodes);
        for (p, n) in self.nodes.iter_mut() {
            if self.chips.production.owns((p.x, p.y, p.z)) { continue; }
            if industry::blocked(n) { n.status = "Exhaust blocked"; continue; }
            if !n.enabled || !n.kind.processor() {
                continue;
            }
            if !self.chips.allows(*p) {
                n.status = "Held by controller";
                continue;
            }
            if stock_order::read(n.kind, n.mode, n.target).is_some() && n.recipe.is_none() {
                match stock_lines.get(p) {
                    None => { n.status = "Needs filtered storage route"; continue; }
                    Some(line) if !line.needed => {
                        n.status = if line.stocked { "Reserve stocked" } else { "Sending to reserve" };
                        continue;
                    }
                    Some(_) => {}
                }
            }
            if fuel_order::is_batch(n) && n.recipe.is_none() {
                let remaining = n.target - 1;
                if remaining == 0 {
                    n.status = "Fuel Delivered";
                    continue;
                }
                let queued = n.output[ETHANOL].saturating_add(fuel_order::in_flight(&self.packets, *p));
                if queued >= remaining {
                    n.status = "Awaiting Storage";
                    continue;
                }
            }
            if n.kind == Kind::Cultivator && n.mode == sap::TAP_MODE {
                sap::step(n, self.sap_trees.binary_search_by_key(&p.to_array(), |t| t.to_array()).is_ok());
                continue;
            }
            if n.kind == Kind::Cultivator && let Some(recipe) = biomatter::recipe(n.mode) {
                let cost = biomatter::step(n, recipe);
                self.stats.power(0, cost);
                continue;
            }
            if let Some(cost) = placer::process(n, size) {
                self.stats.power(0, cost);
                continue;
            }
            if n.kind == Kind::Cultivator && n.mode == recipes::RENDER_MODE && self.creature_rendering_off {
                n.status = "Automation off";
                continue;
            }
            if n.recipe.is_none() && !(n.kind == Kind::Crusher && n.progress > 0) {
                n.recipe = n.choose_recipe(size);
            }
            if n.kind == Kind::Crusher
                && n.recipe.is_none()
                && (n.progress > 0 || blocks::recipe(n).is_some())
            {
                let cost = blocks::step(n);
                industry::produce(n, cost);
                self.stats.power(0, cost);
                continue;
            }
            let Some(recipe) = n.process() else {
                n.status = "Needs input";
                continue;
            };
            let (out, yield_n) = recipe.output;
            if !recipe.ready(n, size) {
                n.recipe = None;
                n.progress = 0;
                n.status = "Needs input";
                continue;
            }
            // Loaded grinding media doubles the byproduct and is spent per batch (parity A03-08).
            let media = n.recipe.and_then(|r| process_table::media(n.kind, r))
                .filter(|&(i, count)| n.input[i] >= count);
            let tiered = xp.is_some() || self.steel_grading; // set only while the automation system is enabled
            let byproduct = recipe.byproduct.map(|(side, amount)| {
                let amount = if tiered { upgrade_table::scale_byproduct(amount, n.upgrade) } else { amount };
                (side, if media.is_some() { amount * 2 } else { amount })
            });
            if n.output[out] > CAPACITY - yield_n
                || byproduct.is_some_and(|(side, amount)| n.output[side] > CAPACITY.saturating_sub(amount))
            {
                n.status = "Output blocked";
                continue;
            }
            if n.kind == Kind::Washer && n.water < 128 {
                n.status = "Needs water";
                continue;
            }
            // Rotating drum turns while a batch runs (automation system only).
            if tiered && n.kind == Kind::Crusher {
                let mut rig = crusher_rig::CrusherRig { angle: (n.phase.fract().abs() * 256.0) as u8, damage: 0 };
                if rig.tick(true, true, true, true) == crusher_rig::RigState::Running {
                    n.phase = f32::from(rig.angle) / 256.0;
                }
            }
            if n.kind == Kind::Assembler && self.contaminated.binary_search_by_key(&p.to_array(), |q| q.to_array()).is_ok() {
                n.status = "Needs clean air";
                continue;
            }
            // Solar evaporation pauses without enough sunlight; progress is kept (parity A13-03).
            if n.kind == Kind::Washer && n.mode == recipes::SOLAR_WASH_MODE
                && self.sunlit_washers.binary_search_by_key(&p.to_array(), |q| q.to_array()).is_err()
            {
                n.status = "Needs daylight and open sky";
                continue;
            }
            // Fermentation stalls while the vessel is too hot; progress is kept.
            if n.kind == Kind::Cultivator && n.mode == recipes::FERMENT_MODE
                && multiblock::temperature(n) > recipes::FERMENT_MAX_C
            {
                n.status = "Too hot to ferment";
                continue;
            }
            if let Some(need) = n.recipe.map(|r| process_table::min_tier(n.kind, r)).filter(|&t| t > 0)
                && (xp.is_some() || self.steel_grading) // set only while the automation system is enabled
                && !self.power.iter().any(|net| net.tier >= need && net.ports.contains(p))
            {
                let have = self.power.iter().filter(|net| net.ports.contains(p)).map(|net| net.tier).max().unwrap_or(0);
                n.status = match (need, have) {
                    (1, 0) => "Needs tier 1 cable (has none)",
                    (2, 0) => "Needs tier 2 cable (has none)",
                    (2, 1) => "Needs tier 2 cable (has tier 1)",
                    (3, 0) => "Needs tier 3 cable (has none)",
                    (3, 1) => "Needs tier 3 cable (has tier 1)",
                    (3, 2) => "Needs tier 3 cable (has tier 2)",
                    (1, _) => "Needs tier 1 cable",
                    (2, _) => "Needs tier 2 cable",
                    (3, _) => "Needs tier 3 cable",
                    _ => "Needs a higher cable tier",
                };
                continue;
            }
            let levels = match (n.kind, n.recipe) {
                (Kind::Fabricator, Some(r)) => recipes::fabrication_levels(r),
                _ => 0,
            };
            let paid_xp = if levels == 0 {
                None
            } else {
                match xp.as_deref().and_then(|&total| super::stations::spend_levels(total, levels)) {
                    Some(left) => Some(left),
                    None => {
                        n.status = "Needs experience";
                        continue;
                    }
                }
            };
            let (target_ticks, step_cap, unit_power) = if tiered && n.kind == Kind::Crusher && n.upgrade > 0 {
                (
                    upgrade_table::scale_ticks(recipe.ticks, n.upgrade),
                    1,
                    upgrade_table::scale_power(recipe.power, n.upgrade),
                )
            } else {
                (recipe.ticks, 1 + n.upgrade, recipe.power)
            };
            let remaining = target_ticks.saturating_sub(n.progress);
            let mut steps = step_cap.min(remaining);
            if n.kind == Kind::Fabricator {
                steps = steps.min(n.energy / unit_power);
            }
            let cost = unit_power * steps;
            if (remaining > 0 && steps == 0) || n.energy < cost {
                n.status = "Needs cable / power";
                continue;
            }
            n.energy -= cost;
            self.stats.power(0, cost);
            n.progress += steps;
            industry::produce(n, steps);
            n.status = "Processing";
            if n.progress >= target_ticks {
                if let (Some(left), Some(total)) = (paid_xp, xp.as_deref_mut()) {
                    *total = left;
                }
                for (i, amount) in recipe.inputs {
                    // A living culture is a catalyst: fibre and power grow new
                    // biomass while the seed remains in the cultivator.
                    if n.kind == Kind::Cultivator && n.mode == 0 && i == 13 {
                        continue;
                    }
                    n.input[i] -= amount;
                }
                if n.kind == Kind::Washer {
                    n.water -= 128;
                }
                if let Some((material, count)) = recipe.block_cost(size) {
                    n.blocks.input[material.index()] -= count;
                }
                n.output[out] += yield_n;
                self.furnace_ingot |= n.kind == Kind::Furnace && matches!(out, 6..=8);
                if let Some((side, amount)) = byproduct {
                    n.output[side] += amount;
                }
                if let Some((i, count)) = media {
                    n.input[i] -= count;
                }
                n.progress = 0;
                n.recipe = None;
            }
        }
        self.run_assemblers();
        self.by_base.record(&self.nodes, &before, &energy_mark);
        for (p, input, output, stock) in before {
            let Some(n) = self.nodes.get(&p) else {
                continue;
            };
            for i in 0..RESOURCE_COUNT {
                if n.input[i] < input[i] {
                    self.stats.used(i, input[i] - n.input[i]);
                }
                if n.output[i] > output[i] {
                    self.stats.made(i, n.output[i] - output[i]);
                }
            }
            if n.stock > stock && matches!(assembler::stock_item(n), Some(super::inventory::Item::Block(b)) if Kind::from_block(b).is_some()) {
                self.stats.kits(n.stock - stock);
            }
        }
        self.by_base.tick(&self.nodes, &mut self.bases, size);
        {
            use overview::Health;
            let (mut s, mut b) = (0u32, 0u32);
            let mut per_kind: std::collections::BTreeMap<&'static str, u32> = Default::default();
            for n in self.nodes.values() {
                match overview::classify(n) {
                    Health::Starved => { s += 1; *per_kind.entry(n.kind.name()).or_default() += 1; }
                    Health::Blocked => { b += 1; *per_kind.entry(n.kind.name()).or_default() += 1; }
                    _ => {}
                }
            }
            self.stats.worst = per_kind.into_iter().max_by_key(|&(_, c)| c).unwrap_or(("", 0));
            self.stats.stalled(s, b);
        }
        self.stats.tick();
        if self.items.is_empty() || self.packets.len() >= transit::MAX_PACKETS {
            return;
        }
        #[cfg(test)]
        if self.reference_routing {
            self.reference_route(size);
            return;
        }
        let mut inbound = routes::Inbound::new(&self.packets);
        self.run_extractors(size, &mut inbound, &stock_lines);
        self.run_distributors(size, &mut inbound);
        self.route_outputs(size, &mut inbound, &stock_lines);
    }
}

/// Collision/picking envelopes for conduit junctions, in voxel coordinates.
/// The same face connections drive the visible tube arms.
pub fn conduit_bounds(world: &World, cell: IVec3) -> Option<Vec<(Vec3, Vec3)>> {
    let size = step(world);
    let p = anchor(cell, size);
    let n = world.factory.nodes.get(&p)?;
    if !sides::is_conduit(n.kind) {
        return None;
    }
    let c = p.as_vec3() + Vec3::splat(size as f32 * 0.5);
    let r = if n.kind == Kind::Cable { 0.10 } else if n.kind == Kind::ExhaustDuct {0.25} else { 0.19 } * size as f32;
    let mut bounds = vec![(c - Vec3::splat(r), c + Vec3::splat(r))];
    for (side, d) in DIRS.into_iter().enumerate() {
        if world.factory.conduit_join(p, side, size) {
            let end = c + d.as_vec3() * size as f32 * 0.5;
            let extent = Vec3::splat(r) * (Vec3::ONE - d.as_vec3().abs());
            bounds.push((c.min(end) - extent, c.max(end) + extent));
        }
    }
    Some(bounds)
}
pub fn solid_point(world: &World, point: Vec3) -> bool {
    let p = point / world.voxel_scale.meters();
    let cell = p.floor().as_ivec3();
    if !world.solid(cell) {
        return false;
    }
    conduit_bounds(world, cell).is_none_or(|bounds| {
        bounds
            .iter()
            .any(|&(a, b)| p.cmpge(a).all() && p.cmple(b).all())
    })
}
pub fn ray_box(origin: Vec3, dir: Vec3, a: Vec3, b: Vec3, max: f32) -> bool {
    let mut low = 0.0_f32;
    let mut high = max;
    for axis in 0..3 {
        if dir[axis].abs() < 1e-6 {
            if origin[axis] < a[axis] || origin[axis] > b[axis] {
                return false;
            }
        } else {
            let x = (a[axis] - origin[axis]) / dir[axis];
            let y = (b[axis] - origin[axis]) / dir[axis];
            low = low.max(x.min(y));
            high = high.min(x.max(y));
        }
    }
    high >= low
}

impl Factory {
    /// Cells of every gas-tank machine, in position order so the tank passes do not depend on
    /// map order. Inside `industry::tick_machines` this is one census shared by all passes;
    /// any other caller gets a fresh scan. Callers still test kind and mode on each node.
    pub(crate) fn tank_cells(&self) -> std::sync::Arc<[IVec3]> {
        if let Some(cells) = &self.tank_census {
            return cells.clone();
        }
        let mut cells: Vec<IVec3> =
            self.nodes.iter().filter(|(_, n)| n.kind == Kind::GasTank).map(|(p, _)| *p).collect();
        cells.sort_unstable_by_key(|p| p.to_array());
        cells.into()
    }
    pub(crate) fn begin_tank_pass(&mut self) {
        self.tank_census = None;
        self.tank_census = Some(self.tank_cells());
    }
    pub(crate) fn end_tank_pass(&mut self) {
        self.tank_census = None;
    }
    /// Positions of piles that melted down since the last call.
    pub fn take_meltdowns(&mut self) -> Vec<IVec3> {
        std::mem::take(&mut self.meltdowns)
    }
}

/// What the look-at panel shows for the assembly under the crosshair.
#[derive(Clone)]
pub struct Probe {
    pub pos: IVec3,
    pub node: Node,
    /// The cable network the assembly is on, if any.
    pub grid: Option<power::NetStats>,
    /// Bricks: the controller of the shell they belong to, when formed.
    pub shell_of: Option<Kind>,
    /// Storage: (stored, capacity, rate) of its energy pool.
    pub pool: Option<(u32, u32, u32)>,
    /// Installed controller: part, revision and output state.
    pub controller: Option<String>,
    pub lab_work: Option<(&'static str, f32)>,
    /// Keep-awake: who pays for this far machine, or what this bank keeps.
    pub awake: Option<String>,
    /// Programmable display: (lit cells, program runs, faulted, signal level read). Dev reports only.
    pub display: Option<(u32, u32, bool, i32, [i32; 8])>,
    /// Inside an up force field that holds beams. Dev reports only.
    pub contained: bool,
    /// Inside an up force field that holds liquid. Dev reports only.
    pub holds_liquid: bool,
    /// Inside an up force field that holds gas. Dev reports only.
    pub holds_gas: bool,
    /// Inside an up force field that holds dropped items. Dev reports only.
    pub holds_item: bool,
    /// Inside an up force field that stops the walking player at its edge. Dev reports only.
    pub holds_player: bool,
}

/// Look-at line for keep-awake banks and the far machines they pay for.
fn awake_line(world: &World, pos: IVec3, node: &Node) -> Option<String> {
    let a = &world.factory.awake;
    let (used, cap) = a.awake();
    if node.kind == Kind::Battery && node.mode == keep_awake::MODE {
        return Some(format!("Keeping {} machines awake · {used} / {cap} in use", a.kept_by(pos)));
    }
    if let Some(bank) = a.payer(pos) {
        let d = (bank - pos).as_vec3() * world.voxel_scale.meters();
        return Some(format!("Kept awake by a battery {:.0} m away · {used} / {cap} in use", d.length()));
    }
    a.is_asleep(pos).then(|| format!("Asleep · {used} / {cap} kept awake"))
}

pub fn probe(world: &World, cell: IVec3) -> Option<Probe> {
    let pos = anchor(cell, step(world));
    let node = world.factory.nodes.get(&pos)?;
    let shell_of = if node.kind.structural() && node.formed {
        Some(if node.kind == Kind::CokeBrick {
            Kind::CokeOven
        } else {
            Kind::BlastFurnace
        })
    } else {
        None
    };
    Some(Probe {
        pos,
        node: node.clone(),
        grid: world.factory.grid(pos),
        shell_of,
        pool: world.factory.pool_of(pos),
        controller: world.factory.chips.summary(pos),
        lab_work: world.factory.chips.production.progress((pos.x, pos.y, pos.z)),
        awake: awake_line(world, pos, node).or_else(|| {
            if !world.rules.systems.enabled("automation") {
                return None;
            }
            recipes::missing_summary(node, |i| {
                engine_content::factory_resources::NAMES.get(i).map_or("?", |s| *s).to_string()
            })
        }),
        display: world.factory.displays.get(&pos.to_array()).map(|d| (d.lit(), d.ticks, d.fault.is_some(), d.signal, [d.inputs[0], d.inputs[1], d.neighbours, i32::try_from(d.steps).unwrap_or(i32::MAX), d.stock, d.charged, d.output, d.link])),
        contained: forcefield::contained(world, pos, forcefield::Filter::Heat),
        holds_liquid: forcefield::contained(world, pos, forcefield::Filter::Liquid),
        holds_gas: forcefield::contained(world, pos, forcefield::Filter::Gas),
        holds_item: forcefield::contained(world, pos, forcefield::Filter::Item),
        holds_player: forcefield::contained(world, pos, forcefield::Filter::Player),
    })
}

/// Review and test fixtures: place a machine without a kit or a player.
pub fn fixture_place(world: &mut World, cell: IVec3, kind: Kind) -> Option<&mut Node> {
    let size = step(world);
    let p = anchor(cell, size);
    let edits: Vec<_> = cells(p, size)
        .into_iter()
        .map(|c| (c, kind.block()))
        .collect();
    world.set_many(&edits);
    // Review fixtures face the camera (+z) so machine fronts are captured.
    let mut node = Node::new(kind);
    node.facing = IVec3::Z;
    world.factory.nodes.insert(p, node);
    world.factory.topology = false;
    world.factory.nodes.get_mut(&p)
}

/// Display colour of a resource, shared by pipe traffic and machine models.
pub fn resource_color(i: usize) -> [f32; 3] {
    match i {
        0 => [0.74, 0.45, 0.22],
        1 => [0.62, 0.70, 0.74],
        2 => [0.62, 0.34, 0.24],
        3 => [0.16, 0.16, 0.18],
        4 => [0.80, 0.92, 0.36],
        5 => [0.72, 0.46, 1.00],
        6 => [0.95, 0.55, 0.25],
        7 => [0.80, 0.86, 0.90],
        8 => [0.72, 0.74, 0.78],
        9 => [0.70, 0.42, 0.22],
        10 => [0.58, 0.64, 0.68],
        11 => [0.52, 0.30, 0.24],
        12 => [0.25, 0.85, 0.72],
        13 => [0.45, 0.82, 0.32],
        14 => [0.78, 0.56, 0.24],
        15 => [0.55, 0.62, 0.72],
        16 => [1.00, 0.62, 0.30],
        17 => [0.40, 0.95, 1.00],
        COKE => [0.23, 0.25, 0.28],
        CREOSOTE => [0.70, 0.34, 0.12],
        CHARCOAL => [0.22, 0.17, 0.15],
        CORDWOOD => [0.56, 0.33, 0.20],
        _ => [0.90, 0.90, 0.90],
    }
}

impl Factory {
    /// Items that lost their route since the last call.
    pub fn take_refunds(&mut self) -> Vec<(usize, u32)> {
        std::mem::take(&mut self.refunds)
    }

    fn release(&mut self, dst: IVec3, item: usize, amount: u32) {
        if let Some(r) = self.reserved.get_mut(&(dst, item)) {
            *r = r.saturating_sub(amount);
            if *r == 0 {
                self.reserved.remove(&(dst, item));
            }
        }
    }

    fn advance_packets(&mut self, dt: f32) {
        if self.packets.is_empty() {
            return;
        }
        let travel = transit::SPEED * dt.clamp(0.0, TICK_SECONDS);
        let mut i = 0;
        while i < self.packets.len() {
            self.packets[i].progress += travel;
            if self.packets[i].arrived() {
                let packet = self.packets.swap_remove(i);
                self.deliver(packet);
            } else {
                i += 1;
            }
        }
    }

    fn deliver(&mut self, packet: transit::Packet) {
        self.release(packet.dst, packet.item, packet.amount);
        let drill_ore = matches!(packet.item, 0..=3)
            && self.nodes.get(&packet.src).is_some_and(|n| n.kind == Kind::MiningDrill)
            && self.nodes.get(&packet.dst).is_some_and(|n| n.kind == Kind::Storage);
        let workshop_metal = self.nodes.get(&packet.src).is_some_and(|n| {
            matches!((n.kind, packet.item), (Kind::Furnace, 8) | (Kind::AlloyKiln | Kind::BlastFurnace, 15))
        })
            && self.nodes.get(&packet.dst).is_some_and(|n| n.kind == Kind::Storage);
        let leftover = match self.nodes.get_mut(&packet.dst) {
            Some(n) if n.accepts(packet.item) => {
                if n.kind == Kind::Storage && n.mode == 2 && n.filter.is_none() {
                    n.filter = Some(packet.item);
                }
                let room = CAPACITY.saturating_sub(n.input[packet.item]);
                let take = packet.amount.min(room);
                n.input[packet.item] += take;
                packet.amount - take
            }
            _ => packet.amount,
        };
        self.workshop_delivery |= workshop_metal && leftover < packet.amount;
        self.drill_delivery |= drill_ore && leftover < packet.amount;
        if packet.item == ETHANOL && leftover < packet.amount
            && self.nodes.get(&packet.dst).is_some_and(|n| n.kind == Kind::Storage)
            && let Some(source) = self.nodes.get_mut(&packet.src).filter(|n| n.kind == Kind::Cultivator)
        {
            if fuel_order::is_batch(source) && source.target > 1 {
                source.target = fuel_order::after_delivery(source.target, packet.amount - leftover);
            }
            self.workshop_delivery = true;
        }
        if leftover > 0 {
            self.refunds.push((packet.item, leftover));
        }
    }

    /// Drop packets whose route no longer exists and return their items.
    fn validate_packets(&mut self) {
        let pipes: HashSet<IVec3> = self
            .items
            .iter()
            .flat_map(|n| n.conduits.iter().copied())
            .collect();
        let packets = std::mem::take(&mut self.packets);
        for packet in packets {
            let inner = &packet.path[1..packet.path.len().saturating_sub(1)];
            let alive =
                self.nodes.contains_key(&packet.dst) && inner.iter().all(|c| pipes.contains(c));
            if alive {
                self.packets.push(packet);
            } else {
                self.release(packet.dst, packet.item, packet.amount);
                self.refunds.push((packet.item, packet.amount));
            }
        }
    }

    /// A barrel with nothing stored yet will take the first shipment only.
    /// A second resource already on the way does not sneak in behind it.
    fn container_takes(&self, cell: IVec3, item: usize) -> bool {
        self.takes_unless(cell, item, || self.packets.iter().any(|p| p.dst == cell && p.item != item))
    }

    /// `container_takes`, with `other_inbound` answering whether a different
    /// resource is already headed to `cell`.
    fn takes_unless(&self, cell: IVec3, item: usize, other_inbound: impl FnOnce() -> bool) -> bool {
        let Some(dest) = self.nodes.get(&cell) else {
            return false;
        };
        if !dest.accepts(item) {
            return false;
        }
        if dest.kind == Kind::Storage && dest.mode == 2 && dest.filter.is_none() {
            let empty = dest.input.iter().all(|n| *n == 0);
            if empty && other_inbound() {
                return false;
            }
        }
        true
    }

    /// A port that can take another shipment of `item` right now.
    fn open_for(&self, q: IVec3, item: usize, inbound: &routes::Inbound) -> bool {
        let dest = &self.nodes[&q];
        let reserved = self.reserved.get(&(q, item)).copied().unwrap_or(0);
        dest.enabled
            && dest.kind != Kind::Feeder
            && dest.input[item].saturating_add(reserved) < CAPACITY
            && self.takes_unless(q, item, || inbound.other_than(q, item))
    }

    /// Extractor pipes pull from adjacent crates and machine outputs.
    fn run_extractors(&mut self, size: i32, inbound: &mut routes::Inbound, stock_lines: &HashMap<IVec3, stock_order::Line>) {
        let mut extractors: Vec<IVec3> = self
            .nodes
            .iter()
            .filter(|(_, n)| n.kind == Kind::Pipe && n.mode == 1 && n.enabled)
            .map(|(p, _)| *p)
            .collect();
        extractors.sort_by_key(|p| (p.x, p.y, p.z));
        for p in extractors {
            if self.packets.len() >= transit::MAX_PACKETS {
                return;
            }
            let Some(&ni) = self.item_net.get(&p) else {
                continue;
            };
            let network = &self.items[ni];
            let filter = self.nodes[&p].filter;
            'pull: for (side, d) in DIRS.into_iter().enumerate() {
                if !self.side_open(p, side) {
                    continue;
                }
                let s = p + d * size;
                let Some(src) = self.nodes.get(&s) else {
                    continue;
                };
                if matches!(
                    src.kind,
                    Kind::Pipe | Kind::Cable | Kind::FluidPipe | Kind::Feeder
                ) {
                    continue;
                }
                let from_crate = src.kind == Kind::Storage;
                let order = stock_order::read(src.kind, src.mode, src.target);
                let fuel_batch = fuel_order::is_batch(src);
                for i in 0..RESOURCE_COUNT {
                    if filter.is_some_and(|f| f != i) {
                        continue;
                    }
                    let have = if from_crate {
                        src.input[i]
                    } else {
                        src.output[i]
                    };
                    let available = have.min(64);
                    if available == 0 {
                        continue;
                    }
                    // Machines before storage, each in rotated port order.
                    let count = network.ports.len();
                    let rotated = (0..2 * count).map(|k| (k >= count, network.ports[(k % count + self.cursor) % count]));
                    for (to_storage, q) in rotated {
                        if q == s {
                            continue;
                        }
                        if i == ETHANOL && fuel_batch && !to_storage {
                            continue;
                        }
                        let reserve = order.filter(|order| order.item == i);
                        if reserve.is_some() && !stock_lines.get(&s).is_some_and(|line| line.dest == q) {
                            continue;
                        }
                        let dest = &self.nodes[&q];
                        if (dest.kind == Kind::Storage) != to_storage
                            || !dest.enabled
                            || dest.kind == Kind::Feeder
                            || !self.takes_unless(q, i, || inbound.other_than(q, i))
                        {
                            continue;
                        }
                        let reserved = self.reserved.get(&(q, i)).copied().unwrap_or(0);
                        let room = reserve.map_or_else(|| CAPACITY.saturating_sub(dest.input[i] + reserved),
                            |order| stock_order::room(order, dest, reserved));
                        let amount = available.min(room);
                        if amount == 0 || (i == ETHANOL && fuel_batch && amount < available) {
                            continue;
                        }
                        let Some(path) = self.routes.path(ni, network, size, s, q, Some(p)) else {
                            continue;
                        };
                        let source = self.nodes.get_mut(&s).unwrap();
                        if from_crate {
                            source.input[i] -= amount;
                        } else {
                            source.output[i] -= amount;
                        }
                        *self.reserved.entry((q, i)).or_insert(0) += amount;
                        inbound.add(q, i);
                        self.packets.push(transit::Packet {
                            item: i,
                            amount,
                            src: s,
                            dst: q,
                            path,
                            progress: 0.0,
                        });
                        self.nodes.get_mut(&p).unwrap().activity = 1.0;
                        break 'pull;
                    }
                }
            }
        }
    }

    /// One distributor pipe per item network moves a single stack from the
    /// fullest container to the emptiest one that will accept it.
    fn run_distributors(&mut self, size: i32, inbound: &mut routes::Inbound) {
        let mut pipes: Vec<IVec3> = self
            .nodes
            .iter()
            .filter(|(_, n)| n.kind == Kind::Pipe && n.mode == 2 && n.enabled)
            .map(|(p, _)| *p)
            .collect();
        pipes.sort_by_key(|p| (p.x, p.y, p.z));
        let mut served = HashSet::new();
        for pipe in pipes {
            if self.packets.len() >= transit::MAX_PACKETS {
                return;
            }
            let Some(&ni) = self.item_net.get(&pipe) else {
                continue;
            };
            if !served.insert(ni) {
                continue;
            }
            let filter = self.nodes[&pipe].filter;
            let storages: Vec<IVec3> = self.items[ni]
                .ports
                .iter()
                .copied()
                .filter(|q| {
                    self.nodes
                        .get(q)
                        .is_some_and(|n| n.kind == Kind::Storage && n.enabled)
                })
                .collect();
            if storages.len() < 2 {
                continue;
            }
            let mut choice: Option<(usize, IVec3, IVec3, u32)> = None;
            for item in 0..RESOURCE_COUNT {
                if filter.is_some_and(|f| f != item) {
                    continue;
                }
                let mut fullest: Option<(IVec3, u32)> = None;
                let mut emptiest: Option<(IVec3, u32)> = None;
                for &q in &storages {
                    let node = &self.nodes[&q];
                    let incoming = self.reserved.get(&(q, item)).copied().unwrap_or(0);
                    let present = node.input[item] + incoming;
                    if node.input[item] > 0 && fullest.is_none_or(|(_, n)| node.input[item] > n) {
                        fullest = Some((q, node.input[item]));
                    }
                    if node.accepts(item) && emptiest.is_none_or(|(_, n)| present < n) {
                        emptiest = Some((q, present));
                    }
                }
                let (Some((src, have)), Some((dst, there))) = (fullest, emptiest) else {
                    continue;
                };
                if src == dst || have <= there {
                    continue;
                }
                let gap = have - there;
                if choice.is_none_or(|(_, _, _, best)| gap > best) {
                    choice = Some((item, src, dst, gap));
                }
            }
            let Some((item, src, dst, gap)) = choice else {
                continue;
            };
            let incoming = self.reserved.get(&(dst, item)).copied().unwrap_or(0);
            let room = CAPACITY.saturating_sub(self.nodes[&dst].input[item] + incoming);
            let have = self.nodes[&src].input[item];
            let amount = gap.min(64).min(have).min(room);
            if amount == 0 {
                continue;
            }
            let Some(path) = self.routes.path(ni, &self.items[ni], size, src, dst, None) else {
                continue;
            };
            self.nodes.get_mut(&src).unwrap().input[item] -= amount;
            *self.reserved.entry((dst, item)).or_insert(0) += amount;
            inbound.add(dst, item);
            self.packets.push(transit::Packet {
                item,
                amount,
                src,
                dst,
                path,
                progress: 0.0,
            });
            let pipe_node = self.nodes.get_mut(&pipe).unwrap();
            pipe_node.activity = 1.0;
            pipe_node.status = "Balancing";
        }
    }

    /// Machine outputs travel to the nearest port that can take them.
    /// Material filters make the processing graph acyclic: feeder -> crusher
    /// -> furnace -> crate, and feeder -> generator. One unit per source per
    /// pass; backpressure retains everything at source.
    fn route_outputs(&mut self, size: i32, inbound: &mut routes::Inbound, stock_lines: &HashMap<IVec3, stock_order::Line>) {
        let mut moved = HashSet::new();
        // Storage sorts after processors, then by distance, then by rotated
        // port order; the keys never tie.
        let mut near: Vec<(u8, i32, i32, IVec3)> = Vec::new();
        // Per resource, the ports (offset, is storage) that could take it when
        // first asked. Inputs do not change during this pass and reservations
        // only grow, so a port missing from a list stays unable to take it.
        let mut open: Vec<Option<Vec<(u32, u8)>>> = vec![None; RESOURCE_COUNT];
        for (ni, network) in self.items.iter().enumerate() {
            let net = &network.ports;
            let mut flow = false;
            if net.is_empty() {
                continue;
            }
            open.iter_mut().for_each(|list| *list = None);
            let port_count = net.len() as i32;
            for k in 0..net.len() {
                let p = net[(k + self.cursor) % net.len()];
                let source = &self.nodes[&p];
                if moved.contains(&p) || (!source.enabled && source.kind != Kind::Assembler) {
                    continue;
                }
                let filter = if source.kind == Kind::Feeder { source.filter } else { None };
                let fuel_request = fuel_order::is_batch(source);
                let order = stock_order::read(source.kind, source.mode, source.target);
                // Snapshot the small buffer once; do not hash the same source
                // for every resource, including empty slots.
                'items: for (i, stock) in source.output.into_iter().enumerate() {
                    if filter.is_some_and(|filter| filter != i) {
                        continue;
                    }
                    let available = stock.min(64);
                    if available == 0 {
                        continue;
                    }
                    let list = open[i].get_or_insert_with(|| {
                        net.iter()
                            .enumerate()
                            .filter(|&(_, &q)| self.open_for(q, i, inbound))
                            .map(|(offset, q)| (offset as u32, u8::from(self.nodes[q].kind == Kind::Storage)))
                            .collect()
                    });
                    near.clear();
                    let reserve = order.filter(|order| order.item == i);
                    for &(offset, storage) in list.iter() {
                        if fuel_request && i == ETHANOL && storage == 0 {
                            continue;
                        }
                        let q = net[offset as usize];
                        if q == p || !self.open_for(q, i, inbound) {
                            continue;
                        }
                        if let Some(order) = reserve {
                            let reserved = self.reserved.get(&(q, i)).copied().unwrap_or(0);
                            if !stock_lines.get(&p).is_some_and(|line| line.dest == q)
                                || stock_order::room(order, &self.nodes[&q], reserved) == 0
                            {
                                continue;
                            }
                        }
                        if fuel_request && i == ETHANOL {
                            let reserved = self.reserved.get(&(q, i)).copied().unwrap_or(0);
                            if CAPACITY.saturating_sub(self.nodes[&q].input[i].saturating_add(reserved)) < available {
                                continue;
                            }
                        }
                        let dist = (q.x - p.x).abs() + (q.y - p.y).abs() + (q.z - p.z).abs();
                        let tie = (offset as i32 + self.cursor as i32) % port_count;
                        near.push((storage, dist, tie, q));
                    }
                    let Some(&(_, _, _, best)) = near.iter().min_by_key(|row| (row.0, row.1, row.2)) else {
                        continue;
                    };
                    if self.packets.len() >= transit::MAX_PACKETS {
                        break 'items;
                    }
                    let mut chosen = self.routes.path(ni, network, size, p, best, None).map(|path| (best, path));
                    if chosen.is_none() {
                        near.sort_unstable_by_key(|row| (row.0, row.1, row.2));
                        chosen = near.iter().skip(1).find_map(|&(_, _, _, q)| {
                            self.routes.path(ni, network, size, p, q, None).map(|path| (q, path))
                        });
                    }
                    let Some((q, path)) = chosen else {
                        continue;
                    };
                    let reserved = self.reserved.get(&(q, i)).copied().unwrap_or(0);
                    let dest = &self.nodes[&q];
                    let room = reserve.map_or_else(|| CAPACITY.saturating_sub(dest.input[i] + reserved),
                        |order| stock_order::room(order, dest, reserved));
                    let amount = available.min(room);
                    if let Some(n) = self.nodes.get_mut(&p) {
                        n.output[i] -= amount;
                    }
                    *self.reserved.entry((q, i)).or_insert(0) += amount;
                    inbound.add(q, i);
                    self.packets.push(transit::Packet {
                        item: i,
                        amount,
                        src: p,
                        dst: q,
                        path,
                        progress: 0.0,
                    });
                    flow = true;
                    moved.insert(p);
                    break 'items;
                }
            }
            if flow {
                for p in &network.conduits {
                    if let Some(n) = self.nodes.get_mut(p) {
                        n.activity = 1.0;
                    }
                }
            }
        }
    }
}
