pub mod logging;
pub mod arena_boss;
pub mod fabrication;
pub mod job_reservation;
pub mod aura;
pub mod frames;
pub mod mana_sources;
pub mod factory_resources;
pub mod factory_defs;
pub mod adventure_defs;
pub mod spells;
pub mod runes;
pub mod vm;
mod spell_validation;
pub mod fittings;
pub mod entity_anim;
pub mod reputation;
pub mod citizen_jobs;
pub mod thin;
pub mod flora;
pub mod stamp;
pub mod biomes;
pub mod climate;
pub mod wind_scale;
pub mod sites;
pub mod interiors;
pub mod soils;
pub mod landmarks;
pub mod shaped;
mod size_class;
pub mod descriptions;
pub mod legends;
pub mod environment;
pub mod portal_layout;
pub mod conversions;
pub mod genetics;
pub mod aspects;
pub mod planes;
pub mod reactions;
pub mod ore;
mod sim_traits;
mod validate;
pub use size_class::SizeClass;
pub use sim_traits::{COHESION_STABLE, SIM_DIRECT, SIM_RULES, SIM_TABLE, SimTraits, ThermalTraits, sim_row};

use glam::IVec3;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum MatterState {
    Vacuum,
    Solid,
    Powder,
    Liquid,
    Gas,
    Plasma,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CollisionKind {
    Passable,
    Solid,
}

/// Shared accident outcomes for industrial machines (scram, coolant loss, breach).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Accident {
    None,
    Scram,
    CoolantLoss,
    Breached,
}

/// Laser reactor phase: ignite, burn, cooldown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ReactorPhase {
    Ignite,
    Burn,
    Cooldown,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LaserReactorDef {
    pub ignite_ticks: u16,
    pub burn_ticks: u16,
    pub heat_per_tick_k: f32,
    pub coolant_removes_k: f32,
    pub scram_above_k: f32,
    pub breach_above_k: f32,
    pub out_energy_per_tick_j: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LaserReactorState {
    pub phase: ReactorPhase,
    pub tick: u16,
    pub heat_k: f32,
}

impl LaserReactorDef {
    /// One fixed step. Returns energy produced and any accident. `cooled`: coolant supplied.
    pub fn step(&self, s: &mut LaserReactorState, cooled: bool) -> (u32, Accident) {
        let burning = s.phase == ReactorPhase::Burn;
        if burning {
            s.heat_k += self.heat_per_tick_k;
        }
        if cooled {
            s.heat_k = (s.heat_k - self.coolant_removes_k).max(0.0);
        }
        if s.heat_k > self.breach_above_k {
            return (0, Accident::Breached);
        }
        if s.heat_k > self.scram_above_k {
            s.phase = ReactorPhase::Cooldown;
            s.tick = 0;
            return (0, if cooled { Accident::Scram } else { Accident::CoolantLoss });
        }
        s.tick = s.tick.saturating_add(1);
        let limit = match s.phase {
            ReactorPhase::Ignite => self.ignite_ticks,
            ReactorPhase::Burn => self.burn_ticks,
            ReactorPhase::Cooldown => u16::MAX,
        };
        if s.tick >= limit {
            s.tick = 0;
            s.phase = match s.phase {
                ReactorPhase::Ignite => ReactorPhase::Burn,
                _ => ReactorPhase::Cooldown,
            };
        }
        (if burning { self.out_energy_per_tick_j } else { 0 }, Accident::None)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RenderKind {
    Invisible,
    Opaque,
    Cutout,
    Liquid,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FluidTraits {
    pub viscosity: f32,
    pub compressibility: f32,
    pub pressure_response: f32,
}

impl FluidTraits {
    pub const NONE: Self = Self {
        viscosity: 0.0,
        compressibility: 0.0,
        pressure_response: 0.0,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MaterialPhysicsTraits {
    pub matter_state: MatterState,
    pub collision: CollisionKind,
    pub density: f32,
    pub hardness: f32,
    pub friction: f32,
    pub restitution: f32,
    pub fluid: FluidTraits,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TintPattern {
    None,
    SumXZParity,
    DiffXZParity,
    AbsSumXZParity,
    SumXZParityPlusYParity,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ColorModel {
    pub base: [f32; 3],
    pub base_tint: f32,
    pub parity_tint: f32,
    pub vertical_tint: f32,
    pub pattern: TintPattern,
}

impl ColorModel {
    pub const fn flat(base: [f32; 3]) -> Self {
        Self {
            base,
            base_tint: 1.0,
            parity_tint: 0.0,
            vertical_tint: 0.0,
            pattern: TintPattern::None,
        }
    }

    pub const fn tinted(
        base: [f32; 3],
        base_tint: f32,
        parity_tint: f32,
        vertical_tint: f32,
        pattern: TintPattern,
    ) -> Self {
        Self {
            base,
            base_tint,
            parity_tint,
            vertical_tint,
            pattern,
        }
    }

    pub fn sample(self, _p: IVec3) -> [f32; 3] {
        // Keep mesh vertex colors neutral. World-space surface painting owns
        // variation; alternating voxel tints caused checkerboards and LOD seams.
        let tint = self.base_tint + self.parity_tint * 0.5 + self.vertical_tint * 0.5;
        [
            self.base[0] * tint,
            self.base[1] * tint,
            self.base[2] * tint,
        ]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MaterialRenderTraits {
    pub kind: RenderKind,
    pub occludes_light: bool,
    pub color: ColorModel,
    pub surface: SurfaceDetail,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SurfaceDetail {
    pub material_id: u32,
    /// Procedural surface family; shared with world_shader.wgsl.
    pub texture_kind: u32,
    pub roughness: f32,
    pub specular: f32,
    pub detail_strength: f32,
    pub ao_strength: f32,
}

impl SurfaceDetail {
    pub fn shader_key(self) -> f32 {
        (self.texture_kind + self.material_id * 64) as f32
    }
    pub const fn new(
        roughness: f32,
        specular: f32,
        detail_strength: f32,
        ao_strength: f32,
    ) -> Self {
        Self {
            texture_kind: 0,
            material_id: 0,
            roughness,
            specular,
            detail_strength,
            ao_strength,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MaterialTags {
    pub selectable: bool,
    pub hotbar_order: Option<u8>,
    pub contributes_to_heightmap: bool,
    pub render_in_lod_decor: bool,
    /// Health per second lost while a body overlaps the block.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub contact_damage: f32,
    /// Which actors a field block stops; default stops none.
    #[serde(default, skip_serializing_if = "FieldFilter::is_open")]
    pub field_filter: FieldFilter,
}

/// Collision mask for field blocks, one policy for every field interaction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FieldFilter {
    pub bodies: bool,
    pub mobs: bool,
    pub players: bool,
    pub projectiles: bool,
    /// When set, the owner passes even if its kind is blocked.
    pub owner_passes: bool,
}

/// Kind of actor testing a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldActor {
    Body,
    Mob,
    Player,
    Projectile,
}

impl FieldFilter {
    pub fn is_open(&self) -> bool {
        *self == Self::default()
    }

    /// True when the actor may pass the field.
    pub fn allows(&self, actor: FieldActor, is_owner: bool) -> bool {
        let blocked = match actor {
            FieldActor::Body => self.bodies,
            FieldActor::Mob => self.mobs,
            FieldActor::Player => self.players,
            FieldActor::Projectile => self.projectiles,
        };
        !blocked || (self.owner_passes && is_owner)
    }
}

/// Single entry point for body, mob, player and projectile field checks.
pub fn field_filter_allows(filter: &FieldFilter, actor: FieldActor, is_owner: bool) -> bool {
    filter.allows(actor, is_owner)
}

fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MaterialDef {
    pub id: BlockId,
    #[serde(deserialize_with = "leak")]
    pub display_name: &'static str,
    pub render: MaterialRenderTraits,
    pub physics: MaterialPhysicsTraits,
    /// Cellular-simulation properties; omitted rows are a generic inert solid.
    #[serde(default, skip_serializing_if = "SimTraits::is_generic")]
    pub sim: SimTraits,
    /// Cellular-simulation stand-in for ids at or past `sim_traits::SIM_DIRECT`,
    /// which have no row of their own in the one-byte sim table. Must be a
    /// lower id. Omitted: Stone. Ignored below `SIM_DIRECT`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sim_as: Option<BlockId>,
    pub tags: MaterialTags,
    /// Class names (e.g. "metal") that `assets/reactions.ron` rows can name with `Tag`.
    #[serde(default, deserialize_with = "leak_names", skip_serializing_if = "<[_]>::is_empty")]
    pub reaction_tags: &'static [&'static str],
}

/// Declares `BlockId` and `ALL_BLOCK_IDS` in table order. The per-block
/// properties live in `assets/materials.ron`, one row per id in this order.
macro_rules! block_ids {
    ( $( $id:ident ),+ $(,)? ) => {
        // Two bytes: 65,535 ids. Saves, regions and the wire store ids as
        // u32/varint/u16; the cellular sim keeps a one-byte `MaterialId` (see
        // `sim_traits::SIM_DIRECT`), so never cast a `BlockId` to `u8`.
        #[repr(u16)]
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
        pub enum BlockId {
            $( $id, )+
        }

        pub const ALL_BLOCK_IDS: &[BlockId] = &[ $(BlockId::$id),+ ];
    };
}

const MATERIALS_RON: &str = include_str!("../../../assets/materials.ron");
/// One `MaterialDef` per `BlockId`, indexed by `id as usize`.
pub static MATERIAL_TABLE: std::sync::LazyLock<Vec<MaterialDef>> = std::sync::LazyLock::new(|| {
    parse_material_table(MATERIALS_RON).unwrap_or_else(|error| panic!("{error}"))
});

/// One measured beam-escape lesson row (`assets/beam_lessons.ron`).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BeamLessonDef {
    pub id: String,
    pub label_key: String,
    pub beam_kind: String,
    pub containment_block: String,
    pub escape_ticks_max: u32,
    pub heat_per_tick_j: u32,
    pub dose_per_tick_usv: u32,
    pub readout_unit: String,
}

/// Parse the beam lesson table.
pub fn parse_beam_lessons(text: &str) -> Result<Vec<BeamLessonDef>, String> {
    ron::from_str(text).map_err(|e| format!("assets/beam_lessons.ron: {e}"))
}

/// Beam lesson rows from `assets/beam_lessons.ron`.
pub fn beam_lessons() -> Vec<BeamLessonDef> {
    parse_beam_lessons(include_str!("../../../assets/beam_lessons.ron")).unwrap_or_default()
}

/// Benthic den ambusher tuning (`assets/benthic_ambush.ron`).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BenthicAmbushDef {
    pub kind: u16,
    pub den_radius_m: f32,
    pub reveal_range_m: f32,
    pub strike_range_m: f32,
    pub arms: u8,
    pub arm_hold_ticks: u32,
    pub arm_damage_per_tick: f32,
    pub break_damage: f32,
    pub escape_ticks: u32,
    pub retreat_ticks: u32,
    pub cooldown_ticks: u32,
}

/// Parse the benthic ambush table.
pub fn parse_benthic_ambush(text: &str) -> Result<Vec<BenthicAmbushDef>, String> {
    ron::from_str(text).map_err(|e| format!("assets/benthic_ambush.ron: {e}"))
}

/// Rows from `assets/benthic_ambush.ron`.
pub fn benthic_ambush() -> Vec<BenthicAmbushDef> {
    parse_benthic_ambush(include_str!("../../../assets/benthic_ambush.ron")).unwrap_or_default()
}

const DISPLAYS_RON: &str =include_str!("../../../assets/displays.ron");
/// Hard caps applied to every display row, whatever the data says.
pub const DISPLAY_MAX_SIDE: u8 = 16;
pub const DISPLAY_MAX_PALETTE: u8 = 64;

/// Cell grid size, palette size and write budget of a programmable display block.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct DisplaySpec {
    pub block: String,
    pub w: u8,
    pub h: u8,
    pub palette: u8,
    pub max_writes_per_step: u16,
}

impl DisplaySpec {
    /// Clamp sizes to the hard caps; zero sides become one.
    pub fn clamped(mut self) -> Self {
        self.w = self.w.clamp(1, DISPLAY_MAX_SIDE);
        self.h = self.h.clamp(1, DISPLAY_MAX_SIDE);
        self.palette = self.palette.clamp(1, DISPLAY_MAX_PALETTE);
        self
    }
}

/// Parse display rows; a bad file yields no rows instead of a panic.
pub fn parse_display_specs(src: &str) -> Vec<DisplaySpec> {
    ron::from_str::<Vec<DisplaySpec>>(src)
        .map(|rows| rows.into_iter().map(DisplaySpec::clamped).collect())
        .unwrap_or_default()
}

/// Display spec for the block named `block`, from `assets/displays.ron`.
pub fn display_spec(block: &str) -> Option<DisplaySpec> {
    static ROWS: std::sync::LazyLock<Vec<DisplaySpec>> =
        std::sync::LazyLock::new(|| parse_display_specs(DISPLAYS_RON));
    ROWS.iter().find(|row| row.block == block).cloned()
}

/// Signal network operation (owner system M09), named in `assets/signal_gates.ron`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
pub enum SignalGateOp { Const, And, Or, Not, Xor, Add, Gt, Latch, Delay, Clock, Input }

/// One gate row from `assets/signal_gates.ron`.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct SignalGateDef {
    pub id: String,
    pub op: SignalGateOp,
    pub inputs: u8,
    #[serde(default)]
    pub delay_steps: u8,
    #[serde(default)]
    pub cost: u32,
}

/// Row or column a display step targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
pub enum DisplaySel { TickModH, TickModW, Fixed(u8), Node(u16) }

/// One display program step; the second value is the 0..=15 cell level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
pub enum DisplayStep { Clear, FillRow(DisplaySel, u8), FillCol(DisplaySel, u8) }

/// One logic node of a display program, naming its gate by id.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct DisplayNodeDef {
    pub gate: String,
    #[serde(default)]
    pub ins: Vec<u16>,
    #[serde(default)]
    pub arg: u8,
}

/// One row from `assets/display_programs.ron`.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct DisplayProgramDef {
    pub id: String,
    #[serde(default)]
    pub nodes: Vec<DisplayNodeDef>,
    pub steps: Vec<DisplayStep>,
}

/// Hard cap on steps per display program, whatever the data says.
pub const DISPLAY_PROGRAM_MAX_STEPS: usize = 32;

/// Parse gate rows; a bad file yields no rows instead of a panic.
pub fn parse_signal_gates(src: &str) -> Vec<SignalGateDef> {
    ron::from_str(src).unwrap_or_default()
}

/// Parse display programs, truncating each to the step cap; a bad file yields no rows.
pub fn parse_display_programs(src: &str) -> Vec<DisplayProgramDef> {
    let mut rows: Vec<DisplayProgramDef> = ron::from_str(src).unwrap_or_default();
    for row in &mut rows { row.steps.truncate(DISPLAY_PROGRAM_MAX_STEPS); }
    rows
}

/// Rows from `assets/signal_gates.ron`.
pub fn signal_gates() -> &'static [SignalGateDef] {
    static ROWS: std::sync::LazyLock<Vec<SignalGateDef>> =
        std::sync::LazyLock::new(|| parse_signal_gates(include_str!("../../../assets/signal_gates.ron")));
    &ROWS
}

/// Rows from `assets/display_programs.ron`.
pub fn display_programs() -> &'static [DisplayProgramDef] {
    static ROWS: std::sync::LazyLock<Vec<DisplayProgramDef>> =
        std::sync::LazyLock::new(|| parse_display_programs(include_str!("../../../assets/display_programs.ron")));
    &ROWS
}

const DIMENSIONS_RON: &str = include_str!("../../../assets/dimensions.ron");

/// Per-world physics and generation constants (a dimlet bundle).
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct DimensionDef {
    pub id: String,
    pub parent: String,
    pub face_edge_m: u32,
    pub gravity: f32,
    pub density: f32,
    pub friction: f32,
    pub seed_salt: u64,
    /// Closed until `gate.boss` is defeated; `None` is always enterable.
    #[serde(default)]
    pub gate: Option<DimensionGateDef>,
}

/// Defeating `boss` sets `flag`, which opens the dimension that carries it.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct DimensionGateDef {
    pub boss: String,
    pub flag: String,
    /// Flag that must already be set before a defeat counts; empty for none.
    #[serde(default)]
    pub requires: String,
}

/// All dimension rows; a bad file yields no rows.
pub fn dimension_defs() -> &'static [DimensionDef] {
    static ROWS: std::sync::LazyLock<Vec<DimensionDef>> =
        std::sync::LazyLock::new(|| ron::from_str(DIMENSIONS_RON).unwrap_or_default());
    &ROWS
}

pub fn dimension_def(id: &str) -> Option<&'static DimensionDef> {
    dimension_defs().iter().find(|d| d.id == id)
}

/// Deterministic world seed from the parent seed, the dimension id and its salt.
pub fn dimension_seed(parent_seed: u64, id: &str) -> u64 {
    let salt = dimension_def(id).map_or(0, |d| d.seed_salt);
    let mut h = parent_seed ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    for b in id.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3);
    }
    h ^ (h >> 29)
}

const INSERTERS_RON: &str = include_str!("../../../assets/inserters.ron");

/// Inserter variant: reach in cells, items per move, fixed-step period, filter slots.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct InserterRow {
    pub id: String,
    pub reach: u32,
    pub stack: u32,
    pub period_steps: u32,
    pub filter_slots: u32,
}

/// All inserter rows; a bad file yields no rows.
pub fn inserter_rows() -> &'static [InserterRow] {
    static ROWS: std::sync::LazyLock<Vec<InserterRow>> =
        std::sync::LazyLock::new(|| ron::from_str(INSERTERS_RON).unwrap_or_default());
    &ROWS
}

/// Atomic move size: stack limited by source stock and reserved destination room.
pub fn inserter_move(row: &InserterRow, source: u32, room: u32) -> u32 {
    row.stack.min(source).min(room)
}

/// Reserve destination room for one inserter; competing inserters share `capacity`
/// so total reserved never exceeds it. Returns the granted amount.
pub fn inserter_reserve(reserved: &mut std::collections::BTreeMap<u32, u32>, dest: u32, capacity: u32, want: u32) -> u32 {
    let held = reserved.entry(dest).or_insert(0);
    let grant = want.min(capacity.saturating_sub(*held));
    *held += grant;
    grant
}

/// Filter predicate: empty filter passes all; otherwise the material must be listed
/// and the list must fit the variant's filter slots.
pub fn inserter_filter_allows(row: &InserterRow, filter: &[u32], material: u32) -> bool {
    filter.is_empty() || (filter.len() as u32 <= row.filter_slots && filter.contains(&material))
}

const FORTRESS_LOOT_RON:&str = include_str!("../../../assets/fortress_loot.ron");

/// Blaze rod drop chance and Eye of Ender count needed to open the End portal.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct FortressLoot {
    pub blaze_rod_chance_permille: u32,
    pub looting_bonus_permille: u32,
    pub eyes_to_open_portal: u8,
}

pub fn fortress_loot() -> &'static FortressLoot {
    static ROW: std::sync::LazyLock<FortressLoot> = std::sync::LazyLock::new(|| {
        ron::from_str(FORTRESS_LOOT_RON).unwrap_or(FortressLoot {
            blaze_rod_chance_permille: 500,
            looting_bonus_permille: 100,
            eyes_to_open_portal: 12,
        })
    });
    &ROW
}

/// Where a content table came from; later variants override earlier ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PackLayer {
    Builtin,
    Global,
    World,
}

/// The table sources actually applied: (layer, table id, FNV-1a hash of the text).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackSet {
    pub layers: Vec<(PackLayer, String, u64)>,
}

impl PackSet {
    /// One hash over every applied layer, suitable for recording in a world save.
    pub fn combined_hash(&self) -> u64 {
        let mut h = fnv1a(&[]);
        for (layer, id, hash) in &self.layers {
            h = fnv1a_step(h, &[*layer as u8]);
            h = fnv1a_step(h, id.as_bytes());
            h = fnv1a_step(h, &hash.to_le_bytes());
        }
        h
    }
}

fn fnv1a_step(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// 64-bit FNV-1a.
pub fn fnv1a(bytes: &[u8]) -> u64 {
    fnv1a_step(0xcbf2_9ce4_8422_2325, bytes)
}

/// Picks the highest-layer readable `<id>.ron` among `dirs`, else the built-in text.
pub fn resolve_table(
    id: &str,
    builtin: &'static str,
    dirs: &[(PackLayer, &std::path::Path)],
) -> (String, PackSet) {
    let mut best: Option<(PackLayer, String)> = None;
    for (layer, dir) in dirs {
        if best.as_ref().is_some_and(|(l, _)| l > layer) {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(dir.join(format!("{id}.ron"))) {
            best = Some((*layer, text));
        }
    }
    let (layer, text) = best.unwrap_or((PackLayer::Builtin, builtin.to_string()));
    let hash = fnv1a(text.as_bytes());
    (text, PackSet { layers: vec![(layer, id.to_string(), hash)] })
}

impl FortressLoot {
    /// Whether a blaze drops a rod for a seeded `hash` and Looting level.
    pub fn rod_drops(&self, hash: u64, looting: u32) -> bool {
        let chance = self.blaze_rod_chance_permille + self.looting_bonus_permille * looting;
        (hash % 1000) < chance as u64
    }

    /// Whether `eyes` socketed eyes open the End portal.
    pub fn portal_opens(&self, eyes: u8) -> bool {
        eyes >= self.eyes_to_open_portal
    }
}

/// Parse and validate a material table text; shared by the compiled-in load and dev reload.
pub fn parse_material_table(src: &'static str) -> Result<Vec<MaterialDef>, String> {
    let rows: Vec<MaterialDef> = ron::from_str(src).map_err(|error| format!("assets/materials.ron: {error}"))?;
    if rows.len() != ALL_BLOCK_IDS.len() {
        return Err("assets/materials.ron must have one row per BlockId".to_string());
    }
    for (i, row) in rows.iter().enumerate() {
        if row.id as usize != i {
            return Err(format!("assets/materials.ron row {i} is {:?}; rows follow BlockId order", row.id));
        }
    }
    let errors = validate::validate(&rows, src);
    if !errors.is_empty() {
        return Err(format!("invalid material table:\n{}", errors.join("\n")));
    }
    Ok(rows)
}

pub use material_reload::{
    material_live_reload_on, material_reload_budget, material_rows_changed, material_table_live, material_table_revision, poll_material_reload,
    reload_material_table, revert_material_table, MaterialReload,
};

mod material_reload {
    use super::*;
    use std::sync::{Arc, RwLock};

    #[derive(Debug, PartialEq, Eq)]
    pub enum MaterialReload { Unchanged, Swapped, Rejected(String) }

    struct Live { table: Arc<Vec<MaterialDef>>, generation: u64, stamp: Option<std::time::SystemTime> }

    static LIVE: std::sync::LazyLock<RwLock<Live>> = std::sync::LazyLock::new(|| {
        RwLock::new(Live { table: Arc::new(MATERIAL_TABLE.clone()), generation: 0, stamp: None })
    });

    /// Current table (last good one) in development builds.
    pub fn material_table_live() -> Arc<Vec<MaterialDef>> {
        LIVE.read().map(|l| l.table.clone()).unwrap_or_else(|p| p.into_inner().table.clone())
    }

    /// Poll `assets/materials.ron` (only with `VOXEL_RON_LIVE_RELOAD=1`); swap in a
    /// validated candidate, keep the last good one on error. The first poll only
    /// records the file stamp, so an untouched file never bumps the revision.
    pub fn poll_material_reload() -> MaterialReload {
        if !material_live_reload_on() { return MaterialReload::Unchanged; }
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/materials.ron");
        let Ok(stamp) = std::fs::metadata(&path).and_then(|m| m.modified()) else { return MaterialReload::Unchanged };
        let Ok(mut live) = LIVE.write() else { return MaterialReload::Unchanged };
        if live.stamp == Some(stamp) { return MaterialReload::Unchanged; }
        let first = live.stamp.is_none();
        live.stamp = Some(stamp);
        if first { return MaterialReload::Unchanged; }
        if live.generation >= RELOAD_CAP {
            return MaterialReload::Rejected(format!("Material reload limit of {RELOAD_CAP} reached; restart to reload again"));
        }
        let result = std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|s| parse_material_table(Box::leak(s.into_boxed_str())));
        match result {
            Ok(rows) => { live.table = Arc::new(rows); live.generation += 1; MaterialReload::Swapped }
            Err(error) => MaterialReload::Rejected(error),
        }
    }

    /// Most reloads one process accepts; each one leaks its parsed names.
    const RELOAD_CAP: u64 = 256;
    /// Parses `reload_material_table` ran (each leaks its names), bounded by `RELOAD_CAP`.
    static LEAKED_PARSES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    /// `--ron-live-reload` (launch flag, parsed once) or `VOXEL_RON_LIVE_RELOAD=1`
    /// enables `reload_material_table`. Off by default.
    pub fn material_live_reload_on() -> bool {
        static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *FLAG.get_or_init(|| std::env::args().any(|a| a == "--ron-live-reload"))
            || std::env::var("VOXEL_RON_LIVE_RELOAD").as_deref() == Ok("1")
    }

    /// Rows whose render colour or surface differ from the compiled-in table.
    pub fn material_rows_changed() -> usize {
        let live = material_table_live();
        MATERIAL_TABLE.iter().zip(live.iter())
            .filter(|(old, new)| {
                let (a, b) = (old.render.surface, new.render.surface);
                old.render.color != new.render.color || a.roughness != b.roughness || a.specular != b.specular
                    || a.detail_strength != b.detail_strength || a.ao_strength != b.ao_strength
            })
            .count()
    }

    /// Reload budget as (leaking parses used, cap, reloads left before a restart is needed).
    pub fn material_reload_budget() -> (u64, u64, u64) {
        let used = LEAKED_PARSES.load(std::sync::atomic::Ordering::Relaxed).max(material_table_revision());
        (used, RELOAD_CAP, RELOAD_CAP.saturating_sub(used))
    }

    /// Revision of the live table: 0 is the compiled-in table, +1 per accepted reload.
    pub fn material_table_revision() -> u64 {
        LIVE.read().map(|l| l.generation).unwrap_or_else(|p| p.into_inner().generation)
    }

    /// Re-read and validate `path` now; on success swap it in and return
    /// (revision, row count). On any error the active table is kept.
    pub fn reload_material_table(path: &std::path::Path) -> Result<(u64, usize), String> {
        if !material_live_reload_on() {
            return Err("Material reload needs --ron-live-reload (or VOXEL_RON_LIVE_RELOAD=1)".to_string());
        }
        if material_table_revision() >= RELOAD_CAP || LEAKED_PARSES.load(std::sync::atomic::Ordering::Relaxed) >= RELOAD_CAP {
            return Err(format!("Material reload limit of {RELOAD_CAP} reached; restart to reload again"));
        }
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        // Every parse leaks its names, accepted or not, so every parse counts toward the cap.
        LEAKED_PARSES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let rows = parse_material_table(Box::leak(text.into_boxed_str()))?;
        let count = rows.len();
        let mut live = LIVE.write().map_err(|_| "material table lock poisoned".to_string())?;
        // Same rows as the live table: keep the revision, so the GPU skips a needless re-upload.
        if *live.table == rows {
            live.stamp = std::fs::metadata(path).and_then(|m| m.modified()).ok();
            return Ok((live.generation, count));
        }
        live.table = Arc::new(rows);
        live.generation += 1;
        live.stamp = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        Ok((live.generation, count))
    }

    /// Swap the compiled-in table back in as a new revision, so the renderer
    /// re-uploads it. Leaks nothing, so the reload limit does not apply.
    pub fn revert_material_table() -> Result<(u64, usize), String> {
        if !material_live_reload_on() {
            return Err("Material revert needs --ron-live-reload (or VOXEL_RON_LIVE_RELOAD=1)".to_string());
        }
        let mut live = LIVE.write().map_err(|_| "material table lock poisoned".to_string())?;
        live.table = Arc::new(MATERIAL_TABLE.clone());
        live.generation += 1;
        Ok((live.generation, MATERIAL_TABLE.len()))
    }
}

/// Display names live for the whole run; leaking them once keeps
/// `MaterialDef` a plain `Copy` row with a `&'static str` name.
fn leak_names<'de, D: serde::Deserializer<'de>>(d: D) -> Result<&'static [&'static str], D::Error> {
    let names = <Vec<String> as serde::Deserialize>::deserialize(d)?;
    Ok(&*Box::leak(names.into_iter().map(|s| &*Box::leak(s.into_boxed_str())).collect::<Vec<&'static str>>().into_boxed_slice()))
}

fn leak<'de, D: serde::Deserializer<'de>>(d: D) -> Result<&'static str, D::Error> {
    <String as serde::Deserialize>::deserialize(d).map(|s| &*Box::leak(s.into_boxed_str()))
}

block_ids! {
    Air,
    Grass,
    Dirt,
    Stone,
    Sand,
    Sandstone,
    SnowGrass,
    Water,
    Log,
    Torch,
    TorchWallNorth,
    TorchWallSouth,
    TorchWallWest,
    TorchWallEast,
    Leaves,
    Bush,
    Gravel,
    Clay,
    Mud,
    Basalt,
    Ice,
    Lava,
    Planks,
    StoneBricks,
    Cobblestone,
    CoalOre,
    IronOre,
    PineLeaves,
    FungalSoil,
    MushroomStem,
    GlowCap,
    RedCap,
    Limestone,
    CopperOre,
    TinOre,
    Crystal,
    WeatheredBricks,
    SalvageCrate,
    Workbench,
    Smelter,
    CoalGenerator,
    Crusher,
    ElectricFurnace,
    FeedHopper,
    StorageCrate,
    ItemPipe,
    PowerCable,
    Bioreactor,
    SurveyCache,
    CultivatorCache,
    AlloyKiln,
    Fabricator,
    Cultivator,
    MiningDrill,
    WaterPump,
    FluidPipe,
    WaterTank,
    OreWasher,
    Fire,
    Smoke,
    Steam,
    Ash,
    RigidCore,
    CopperBlock,
    SilverBlock,
    GoldBlock,
    PlatinumBlock,
    MithrilBlock,
    MirageBrick,
    VoidStone,
    StarGlass,
    MirageVoid,
    BatteryBank,
    CokeOven,
    BlastFurnace,
    CokeOvenBrick,
    BlastBrick,
    InductionCasing,
    InductionPort,
    InductionCell,
    InductionProvider,
    Transformer,
    Assembler,
    Bedrock,
    TombStone,
    AmberCap,
    UmberCap,
    GroveMoss,
    Bookcase,
    CarvedStone,
    GlazedTiles,
    Bed,
    RoofTiles,
    LimePlaster,
    TimberPost,
    TimberBeamX,
    TimberBeamZ,
    DressedStone,
    OakDoor, OakDoorOpen, OakDoorUpper, OakDoorUpperOpen, OakDoorZ, OakDoorZOpen, OakDoorZUpper, OakDoorZUpperOpen, OakTrapdoor, OakTrapdoorOpen, OakTrapdoorZ, OakTrapdoorZOpen, OakTrapdoorTop, OakTrapdoorTopOpen, OakTrapdoorZTop, OakTrapdoorZTopOpen, Lever, LeverOn,
    Ladder, LadderSouth, LadderWest, LadderEast, Vines, VinesSouth, VinesWest, VinesEast, Sapling,
    SnowLayer,
    SignPost, SignPostSouth, SignPostWest, SignPostEast, WallSign, WallSignSouth, WallSignWest, WallSignEast, Chest, Lectern, Tnt,
    PlankStairs, PlankStairsSouth, PlankStairsWest, PlankStairsEast, BrickStairs, BrickStairsSouth, BrickStairsWest, BrickStairsEast,
    CobbleStairs, CobbleStairsSouth, CobbleStairsWest, CobbleStairsEast, PlankSlab, BrickSlab, CobbleSlab, PlankFence, BrickFence, CobbleFence,
    SearedBrick, SmelteryController, SmelteryDrain, SmelteryFaucet, CastingTable, CastingBasin, MoltenCopper, MoltenTin, MoltenIron, MoltenBronze, TinBlock, IronBlock, BronzeBlock, MoltenSteel, SteelBlock,
    Anvil, BrewingStand, Stonecutter, Grindstone,
    WhitePlaster,
    Paydirt,
    GoldQuartz,
    Bamboo, BambooShoot,
    WheatCrop, CarrotCrop, BeetCrop, CropShoot,
    ExhaustDuct, Chimney, DustFilter, WetScrubber, GasTank, GasGenerator, IndustrialWaste,
    Hellstone,
    Concrete, SteelPlate, RustedSteel, HazardPaint, WindowGlass, ChestCopper, ChestIron, ChestSteel,
    Sugarcane, SugarcaneShoot,
    EnchantingTable,
    KilnScale, KilnLining,
    Quarry,
    SulfuricAcid,
    Kelp, Seagrass, WaterShoot, LilyPad, Cattail, SeaOats, MangrovePropagule, MangroveRoots,
    BerryBush, SweetBerries, FruitBud, Apple, Cherry, Fig, CocoaPod, TrellisVine, Grapes,
    Potato, Onion, Cabbage, Tomato, Pumpkin, Melon, GourdVine, RiceCrop,
    Lavender, Orchid, Cactus, Agave, CaveVine, GlowBerries, Dripleaf, SporeBlossom,
    ManaFlower, CollectorFlower, IronFern,
    MoltenGold,
    Chalcopyrite, Malachite, Hematite, Magnetite, Cassiterite,
    ClaimStake,
    CropHarvester,
    // Dungeon quest seals (generator 294, save 72): opened with dungeon keys.
    LockedDoor, BossDoor,
    // The Lightless (save 74): its stone, the foxfire refuges and the gate block.
    LightlessStone, FoxfireMoss, LightlessShaft,
    // The Gilded Cave (save 75): its gate, cave rock, hoard and palace blocks.
    // `gilded_surfaces.wgsl` keys on these ids; keep them contiguous.
    GildedGate, OchreSandstone, GrottoStone, GoldCoins, JeweledGold,
    ZigzagTile, LozengeTile, StarTile, LapisBrick, GildedRelief,
    InlaidMarble, CarvedSandstone, ScaleTile, Sunstone,
    // The Highfold and the Gloaming (save 76): their gates and the dusk forest.
    HighfoldGate, GloamingGate, GloamingMoss, GloamingLog, GloamingLeaves,
    MechanicalButton, MechanicalButtonOn, PressurePlate, PressurePlateOn,
    PalmLeaves,
    BoundTorch, BoundTorchWallNorth, BoundTorchWallSouth, BoundTorchWallWest, BoundTorchWallEast, IronTorch, IronTorchWallNorth, IronTorchWallSouth, IronTorchWallWest, IronTorchWallEast,
    ShieldDoor, ShieldDoorOpen, ShieldDoorUpper, ShieldDoorUpperOpen,
    ShieldDoorZ, ShieldDoorZOpen, ShieldDoorZUpper, ShieldDoorZUpperOpen,
    ExposureMeter,
    TransmissionTower,
    SteelTransmissionTower,
    ResonantTransmissionTower,
    ThermalHotBlock,
    ThermalColdBlock,
    ServiceTransformer,
    ServiceMeter,
    MobGrinder,
    // Mob seeds: a chunk cut from a dagger kill and the crop grown from chunks.
    ImpChunk, CoalBloom,
    // Soil spoiled by spent mana (world/taint.rs); spreads to grass and dirt, ash repairs it.
    TaintedSoil,
    // Radioactive fission residue: a loose grey-green powder that is dug up to clean a site.
    Fallout,
    // Station fit-out (save 85): white hull panelling and a lit ceiling strip.
    HullPanel, LightStrip,
    // Dropped by the hall wardens; key item for the Otherside (L114, not yet consumed).
    HeartOfTheDeep,
    // Dormant chaos ore and its shard (B-DE-10); no generator places the ore yet.
    UnstableOre, UnstableShard,
    // Pedogenic horizons (save 93, generator 715 `soils.ron`): mollic A, peat,
    // albic E, spodic Bhs, oxic Bo, argillic Bt, gley, redox mottles, caliche,
    // loess and stratified alluvium. Colours follow Munsell soil charts.
    MollicLoam, Peat, AlbicSilt, SpodicHumus, OxicEarth, ArgillicClay,
    GleyClay, IronMottle, Caliche, Loess, AlluvialSilt,
    // Gate 716 palm fruit; breaks into a coconut (save 94).
    Coconut,
}

// Packed material IDs consumed by the recovered industrial WGSL finishes.
// Append new block identities; never insert before existing identities.
const _: () = assert!(BlockId::Concrete as u32 + 1 == 192
    && BlockId::SteelPlate as u32 + 1 == 193 && BlockId::RustedSteel as u32 + 1 == 194
    && BlockId::HazardPaint as u32 + 1 == 195 && BlockId::WindowGlass as u32 + 1 == 196
    && BlockId::SulfuricAcid as u32 + 1 == 206 && BlockId::Bed as u32 + 1 == 92);
// Packed material IDs of the Gilded Cave blocks, read by `gilded_surfaces.wgsl`.
const _: () = assert!(BlockId::GildedGate as u32 + 1 == 256 && BlockId::Sunstone as u32 + 1 == 269);
// Packed material IDs of the dusk forest finishes in world_shader.wgsl.
const _: () = assert!(BlockId::GloamingMoss as u32 + 1 == 272
    && BlockId::GloamingLog as u32 + 1 == 273 && BlockId::GloamingLeaves as u32 + 1 == 274);

const _: () = assert!(BlockId::PalmLeaves as u32 + 1 == 279);
// Terrain leaf masks use the stable shader material keys.
const _: () = assert!(BlockId::Leaves as u32 + 1 == 15
    && BlockId::Bush as u32 + 1 == 16 && BlockId::PineLeaves as u32 + 1 == 28);

static HOTBAR_DEFAULTS: LazyLock<Vec<BlockId>> = LazyLock::new(|| {
    let mut slots = MATERIAL_TABLE
        .iter()
        .filter_map(|def| def.tags.hotbar_order.map(|order| (order, def.id)))
        .collect::<Vec<_>>();
    slots.sort_by_key(|(order, _)| *order);
    slots.into_iter().map(|(_, id)| id).collect()
});

/// Renderer-only families; low six bits of SurfaceDetail::shader_key.
/// These do not change BlockId or checkpoint identity.
pub mod terrain_family {
    pub const GRAVEL: u32 = 33;
    pub const TUFT: u32 = 34;
    pub const PEBBLE: u32 = 35;
    pub const CAPPED_TURF: u32 = 36;
    /// Warm emissive fungus gills (Amberroot grove); also a local light source.
    pub const AMBER_GILL: u32 = 37;
    /// Loose ash: fine grey powder. Family 0 would paint it as climate turf.
    pub const ASH: u32 = 38;
    /// Use the authored voxel colour with the generic block finish.
    pub const GENERIC_BLOCK: u32 = 39;
}

pub mod torch_tiers;

impl BlockId {
    pub fn chest_tier(self) -> Option<u8> {
        match self { Self::Chest => Some(0), Self::ChestCopper => Some(1), Self::ChestIron => Some(2), Self::ChestSteel => Some(3), _ => None }
    }
    pub fn chest_slots(self) -> usize { self.chest_tier().map_or(0, |tier| 27 + usize::from(tier) * 9) }

    /// Attachment origin in the owning voxel; model dimensions are in metres.
    pub fn torch_anchor(self) -> glam::Vec3 {
        if self.torch_shape() == Self::Torch {
            glam::Vec3::new(0.5, 0.0, 0.5)
        } else {
            glam::Vec3::new(0.5, 0.38, 0.5)
                + self.torch_support_offset().unwrap_or(IVec3::ZERO).as_vec3() * 0.5
        }
    }

    pub fn torch_point_meters(
        self,
        cell: glam::Vec3,
        model_point: glam::Vec3,
        scale: f32,
    ) -> glam::Vec3 {
        let anchor = self.torch_anchor();
        (cell + anchor) * scale + model_point - anchor
    }
    pub fn is_model(self) -> bool {
        matches!(
            self,
            Self::CoalGenerator
                | Self::Crusher
                | Self::ElectricFurnace
                | Self::FeedHopper
                | Self::StorageCrate
                | Self::ItemPipe
                | Self::PowerCable
                | Self::TransmissionTower
                | Self::SteelTransmissionTower
                | Self::ResonantTransmissionTower
                | Self::ServiceTransformer
                | Self::ServiceMeter
                | Self::Bioreactor
                | Self::AlloyKiln
                | Self::Fabricator
                | Self::Cultivator
                | Self::MiningDrill
                | Self::Quarry
                | Self::WaterPump
                | Self::FluidPipe
                | Self::WaterTank
                | Self::OreWasher
                | Self::BatteryBank
                | Self::CokeOven
                | Self::BlastFurnace
                | Self::CokeOvenBrick
                | Self::BlastBrick
                | Self::InductionCasing
                | Self::InductionPort
                | Self::InductionCell
                | Self::InductionProvider
                | Self::Transformer
                | Self::Assembler
                | Self::ExhaustDuct | Self::Chimney | Self::DustFilter
                | Self::WetScrubber | Self::GasTank | Self::GasGenerator
        )
    }
    pub const COUNT: usize = ALL_BLOCK_IDS.len();

    /// The base soil block a pedogenic horizon block behaves as for farming,
    /// digging and the soil sim; every other block maps to itself.
    pub const fn soil_equivalent(self) -> Self {
        match self {
            Self::MollicLoam | Self::SpodicHumus | Self::Loess | Self::AlluvialSilt => Self::Dirt,
            Self::Peat => Self::Mud,
            Self::AlbicSilt => Self::Sand,
            Self::OxicEarth | Self::ArgillicClay | Self::GleyClay | Self::IronMottle => Self::Clay,
            Self::Caliche => Self::Gravel,
            other => other,
        }
    }

    pub fn from_u32(raw: u32) -> Self {
        ALL_BLOCK_IDS
            .get(raw as usize)
            .copied()
            .unwrap_or(BlockId::Air)
    }

    pub const fn as_u32(self) -> u32 {
        self as u32
    }

    pub fn material(self) -> &'static MaterialDef {
        &MATERIAL_TABLE[self as usize]
    }

    pub fn display_name(self) -> &'static str {
        self.material().display_name
    }

    pub fn color(self, p: IVec3) -> [f32; 3] {
        self.material().render.color.sample(p)
    }

    pub fn surface(self) -> SurfaceDetail {
        let mut surface = self.material().render.surface;
        surface.material_id = self as u32 + 1;
        if let Some(base) = shaped::base(self) {
            surface.texture_kind = base.surface().texture_kind;
            return surface;
        }
        surface.texture_kind = match self {
            Self::Fire => 42,
            Self::Smoke => 43,
            Self::Steam => 44,
            Self::Ash => terrain_family::ASH,
            Self::Grass | Self::GloamingMoss => 1,
            Self::Dirt | Self::Mud | Self::Clay => 2,
            b if b.soil_equivalent() != b => 2,
            Self::Stone | Self::Basalt | Self::Hellstone | Self::LightlessStone | Self::LightlessShaft => 3,
            Self::Gravel | Self::Paydirt => terrain_family::GRAVEL,
            Self::Sand | Self::Sandstone => 4,
            Self::Log | Self::GloamingLog => 5,
            Self::Leaves | Self::Bush | Self::PineLeaves | Self::GloamingLeaves | Self::PalmLeaves => 6,
            Self::Vines | Self::VinesSouth | Self::VinesWest | Self::VinesEast | Self::Sapling => 6,
            Self::Ladder | Self::LadderSouth | Self::LadderWest | Self::LadderEast => 11,
            Self::SnowGrass => 7,
            Self::Water => 8,
            Self::Ice | Self::SnowLayer => 9,
            Self::Lava | Self::SulfuricAcid => 10,
            Self::Planks | Self::Bed | Self::Tnt => 11,
            Self::RoofTiles => 46,
            Self::LimePlaster | Self::WhitePlaster => 54,
            Self::TimberPost => 55,
            Self::TimberBeamX => 56,
            Self::TimberBeamZ => 57,
            Self::DressedStone | Self::TombStone => 58,
            Self::Bookcase => 45,
            Self::CarvedStone | Self::GlazedTiles => 12,
            Self::Concrete | Self::SteelPlate | Self::RustedSteel | Self::HazardPaint | Self::WindowGlass => 12,
            Self::ChestCopper | Self::ChestIron | Self::ChestSteel => 11,
            Self::StoneBricks => 12,
            Self::Cobblestone => 13,
            Self::CoalOre => 14,
            Self::IronOre | Self::Hematite | Self::Magnetite | Self::GoldQuartz => 15,
            Self::FungalSoil | Self::GroveMoss => 16,
            Self::MushroomStem => 17,
            Self::GlowCap => 18,
            Self::RedCap => 19,
            Self::AmberCap => terrain_family::AMBER_GILL,
            // Fungal flesh streaks; family 0 would take the climate turf paint.
            Self::UmberCap => 17,
            Self::Limestone => 3,
            Self::CopperOre | Self::Chalcopyrite | Self::Malachite => 20,
            Self::TinOre | Self::Cassiterite => 21,
            Self::Crystal => 22,
            Self::WeatheredBricks => 12,
            Self::SalvageCrate => 23,
            Self::Workbench => 24,
            Self::Smelter => 25,
            Self::CoalGenerator => 26,
            Self::Crusher => 27,
            Self::ElectricFurnace => 28,
            Self::FeedHopper => 29,
            Self::StorageCrate => 23,
            Self::ItemPipe => 30,
            Self::CopperBlock | Self::TinBlock | Self::IronBlock | Self::BronzeBlock | Self::SteelBlock => 47,
            Self::SilverBlock => 48,
            Self::GoldBlock => 49,
            Self::PlatinumBlock => 50,
            Self::MithrilBlock => 51,
            Self::MirageBrick => 12,
            Self::VoidStone => 52,
            Self::StarGlass => 53,
            Self::MirageVoid => 52,
            Self::PowerCable => 31,
            Self::Bioreactor => 32,
            Self::SurveyCache => 23,
            Self::CultivatorCache => 23,
            // Gilded Cave blocks share the masonry family; the shader picks
            // each surface by block id (see `gilded_surfaces.wgsl`).
            Self::GildedGate | Self::OchreSandstone | Self::GrottoStone | Self::GoldCoins
            | Self::JeweledGold | Self::ZigzagTile | Self::LozengeTile | Self::StarTile
            | Self::LapisBrick | Self::GildedRelief | Self::InlaidMarble | Self::CarvedSandstone
            | Self::ScaleTile | Self::Sunstone => 12,
            _ => terrain_family::GENERIC_BLOCK,
        };
        surface
    }

    /// Illusion blocks: drawn as stone, but the body passes through them.
    /// Undiggable: only mechanisms (keys, puzzles, reliquaries) remove it.
    pub fn is_seal(self) -> bool {
        matches!(self, Self::TombStone | Self::LockedDoor | Self::BossDoor)
    }

    pub fn is_mirage(self) -> bool {
        matches!(self, Self::MirageBrick | Self::MirageVoid)
    }

    pub fn is_solid(self) -> bool {
        matches!(self.material().physics.collision, CollisionKind::Solid)
    }

    /// Foliage with alpha-tested pixel gaps in the terrain renderer.
    pub fn is_leaf_cutout(self) -> bool {
        matches!(self, Self::Leaves | Self::PineLeaves | Self::PalmLeaves | Self::Bush | Self::GloamingLeaves)
    }

    pub fn is_opaque(self) -> bool {
        if self.is_model() {
            return false;
        }
        self.material().render.occludes_light
    }

    pub fn is_empty(self) -> bool {
        matches!(self.material().render.kind, RenderKind::Invisible)
    }

    /// Mesher classification bits; the predicates stay the source of truth.
    pub const MESH_OPAQUE_SOLID: u8 = 1;
    pub const MESH_EMPTY: u8 = 2;
    pub const MESH_MODEL: u8 = 4;
    pub const MESH_TORCH: u8 = 8;
    pub const MESH_PALM_LEAF: u8 = 16;
    pub const MESH_WATER: u8 = 32;
    pub const MESH_THIN: u8 = 64;
    pub const MESH_FITTING: u8 = 128;

    pub fn mesh_flags(self) -> u8 {
        (u8::from(fittings::state(self).is_some()) * Self::MESH_FITTING)
            | (u8::from(thin::is_thin(self)) * Self::MESH_THIN)
            | (u8::from(self == BlockId::PalmLeaves) * Self::MESH_PALM_LEAF)
            | (u8::from(self == BlockId::Water) * Self::MESH_WATER)
            | self.mesh_flags_base()
    }

    fn mesh_flags_base(self) -> u8 {
        (u8::from(self.is_opaque() && !self.is_leaf_cutout()) * Self::MESH_OPAQUE_SOLID)
            | (u8::from(self.is_empty()) * Self::MESH_EMPTY)
            | (u8::from(self.is_model()) * Self::MESH_MODEL)
            | (u8::from(self.is_torch()) * Self::MESH_TORCH)
    }

    /// Cached `mesh_flags` for every id, indexed by `id as u16`.
    pub fn mesh_flags_table() -> &'static [u8] {
        static TABLE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
        TABLE.get_or_init(|| {
            let len = ALL_BLOCK_IDS.iter().map(|b| *b as usize + 1).max().unwrap_or(0);
            let mut t = vec![0u8; len];
            for b in ALL_BLOCK_IDS {
                t[*b as usize] = b.mesh_flags();
            }
            t
        })
    }

    /// Health per second a body overlapping this block loses.
    pub fn contact_damage(self) -> f32 {
        self.material().tags.contact_damage
    }

    pub fn is_liquid(self) -> bool {
        matches!(self.material().render.kind, RenderKind::Liquid)
            || matches!(self.material().physics.matter_state, MatterState::Liquid)
    }

    pub fn is_torch(self) -> bool { self.torch_tier().is_some() }

    /// Blocks kept in `ChunkData::torches`, the index the local light list reads.
    pub fn is_light_source(self) -> bool {
        self.is_torch() || matches!(self, BlockId::AmberCap | BlockId::GlowBerries | BlockId::FoxfireMoss | BlockId::LightlessShaft
            | BlockId::GildedGate | BlockId::Sunstone | BlockId::HighfoldGate | BlockId::GloamingGate
            | BlockId::LightStrip)
    }

    pub fn is_ray_pickable(self) -> bool {
        // A mirage is an illusion for the body, not for the pickaxe.
        self.is_solid() || self.is_torch() || self.is_mirage() || thin::is_thin(self)
    }

    pub fn torch_support_offset(self) -> Option<IVec3> {
        match self.torch_shape() {
            BlockId::Torch => Some(IVec3::new(0, -1, 0)),
            BlockId::TorchWallNorth => Some(IVec3::new(0, 0, 1)),
            BlockId::TorchWallSouth => Some(IVec3::new(0, 0, -1)),
            BlockId::TorchWallWest => Some(IVec3::new(1, 0, 0)),
            BlockId::TorchWallEast => Some(IVec3::new(-1, 0, 0)),
            _ => None,
        }
    }

    pub fn torch_from_attachment(normal: IVec3) -> Option<Self> {
        match normal {
            IVec3 { x: 0, y: 1, z: 0 } => Some(BlockId::Torch),
            IVec3 { x: 0, y: 0, z: -1 } => Some(BlockId::TorchWallNorth),
            IVec3 { x: 0, y: 0, z: 1 } => Some(BlockId::TorchWallSouth),
            IVec3 { x: -1, y: 0, z: 0 } => Some(BlockId::TorchWallWest),
            IVec3 { x: 1, y: 0, z: 0 } => Some(BlockId::TorchWallEast),
            _ => None,
        }
    }

    /// Floor when the face points along local up, otherwise a wall mount.
    /// A downward world face is a floor wherever local up is not world up.
    pub fn torch_for_face(normal: IVec3, up: glam::Vec3) -> Option<Self> {
        let n = normal.as_vec3();
        let up = up.normalize_or_zero();
        if n.length_squared() > 0.0 && n.normalize().dot(up) > 0.55 {
            return Some(BlockId::Torch);
        }
        Self::torch_from_attachment(normal)
    }

    pub fn hotbar_defaults() -> &'static [BlockId] {
        hotbar_defaults()
    }
}

pub fn material_defs() -> &'static [MaterialDef] {
    &MATERIAL_TABLE
}

pub fn hotbar_defaults() -> &'static [BlockId] {
    HOTBAR_DEFAULTS.as_slice()
}

pub fn hotbar_block(slot: usize) -> Option<BlockId> {
    hotbar_defaults().get(slot).copied()
}


#[cfg(test)]
mod tests {
    use super::*;
    use glam::{IVec3, Vec3};

    #[test]
    fn a_floor_facing_local_up_takes_a_standing_torch() {
        assert_eq!(BlockId::torch_for_face(IVec3::Y, Vec3::Y), Some(BlockId::Torch));
        assert_eq!(BlockId::torch_for_face(IVec3::NEG_Y, Vec3::NEG_Y), Some(BlockId::Torch));
        assert_eq!(BlockId::torch_for_face(IVec3::X, Vec3::X), Some(BlockId::Torch));
        assert_eq!(
            BlockId::torch_for_face(IVec3::X, Vec3::Y),
            Some(BlockId::TorchWallEast)
        );
        assert_eq!(BlockId::torch_for_face(IVec3::NEG_Y, Vec3::Y), None);
    }

    #[test]
    fn leafy_occluders_are_solid_so_the_camera_cannot_enter_them() {
        for block in [BlockId::Leaves, BlockId::Bush, BlockId::PineLeaves] {
            assert!(
                block.is_solid(),
                "{} is an opaque/cutout occluder and must collide",
                block.display_name()
            );
        }
    }
}

#[cfg(test)]
mod material_table {
    use super::*;

    /// Serialising the loaded table reproduces the file (minus its comment
    /// header), so the file is the single source of truth.
    #[test]
    fn materials_ron_round_trips() {
        let text = ron::ser::to_string_pretty(&MATERIAL_TABLE[..], ron::ser::PrettyConfig::new()).unwrap().replace('\r', "");
        let file = MATERIALS_RON.replace('\r', "");
        let body = match file.find("\n[\n") {
            Some(i) => &file[i + 1..],
            None => file.as_str(),
        };
        let (a, b) = (text.trim_end(), body.trim_end());
        if a != b {
            let i = a.bytes().zip(b.bytes()).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
            let lo = i.saturating_sub(60);
            panic!(
                "assets/materials.ron differs from the loaded table at byte {i}; run `cargo test dump_materials_ron -- --ignored`.\n table: {:?}\n  file: {:?}",
                &a[lo..(i + 60).min(a.len())],
                &b[lo..(i + 60).min(b.len())]
            );
        }
    }

    /// Rewrites assets/materials.ron from the loaded table (keeps the header).
    #[test]
    #[ignore = "writes assets/materials.ron"]
    fn dump_materials_ron() {
        let header = MATERIALS_RON.split("[").next().unwrap_or("");
        let text = ron::ser::to_string_pretty(&MATERIAL_TABLE[..], ron::ser::PrettyConfig::new()).unwrap();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/materials.ron");
        std::fs::write(path, format!("{header}{text}")).unwrap();
    }
}
