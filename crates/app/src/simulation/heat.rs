//! Per-material heat factors for the sparse lattice, read from
//! `assets/materials.ron`, and the latent store of a phase change.
//!
//! The lattice runs far faster than real conduction through metre cells, so
//! factors are relative to a reference rock and clamped to a 16:1 range.
//! Gases and fire stand for convection, not conduction, and keep the
//! reference factors.
use super::sandbox::ThermalCell;
use crate::world::BlockId;
use engine_content::{ALL_BLOCK_IDS, MaterialDef, MatterState};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

/// Exchange per face between two reference cells, per step.
const BASE: f32 = 0.04;
/// Volumetric heat capacity of the reference rock, J/(m³·K).
const REFERENCE_CAPACITY: f32 = 2.0e6;
/// Still air against a solid or liquid face: a thin film limits the
/// exchange, so frost ice in 20 °C air lasts about 45 s at 1 m cells.
const AIR_FILM: f32 = 0.05;
const KELVIN: f32 = 273.15;

#[derive(Clone, Copy, Debug)]
pub struct Heat {
    /// Heat capacity relative to the reference rock.
    pub capacity: f32,
    /// Conductance factor, square root of W/(m·K) so copper does not drown the scale.
    pub conductance: f32,
    pub gas: bool,
    /// Still air, as opposed to fire, smoke or steam.
    pub air: bool,
    pub melt_c: Option<f32>,
    pub boil_c: Option<f32>,
    pub cool_c: Option<f32>,
    pub ignite_c: Option<f32>,
    pub fuel: f32,
    /// Latent heat of fusion in kelvin of this material's own capacity.
    pub fusion_k: f32,
}

/// Heat factors of one material row, as the thermal step reads them.
fn row(def: &MaterialDef) -> Heat {
    let t = def.sim.thermal;
    let gas = matches!(def.physics.matter_state, MatterState::Vacuum | MatterState::Gas | MatterState::Plasma);
    let celsius = |k: Option<f32>| k.map(|k| k - KELVIN);
    Heat {
        capacity: if gas { 1.0 } else { (def.physics.density * t.capacity / REFERENCE_CAPACITY).clamp(0.25, 4.0) },
        conductance: if gas { 1.0 } else { t.conductivity.sqrt().clamp(0.25, 4.0) },
        gas,
        air: def.physics.matter_state == MatterState::Vacuum,
        melt_c: celsius(t.melt),
        boil_c: celsius(t.boil),
        cool_c: celsius(t.cool),
        ignite_c: celsius(t.ignite),
        fuel: t.fuel,
        fusion_k: if t.capacity > 0.0 { t.fusion / t.capacity } else { 0.0 },
    }
}

/// One block's factors as plain atomics (f32 bits, `None` as NaN bits), so a
/// dev reload can swap values while `of` stays lock-free.
struct Slot {
    f: [AtomicU32; 8],
    gas: AtomicBool,
    air: AtomicBool,
    /// Sequence lock: odd while a reload writes this row, so `load` never
    /// returns a row mixing old and new fields.
    seq: AtomicU32,
}

/// Serialises dev reload writers (the dev panel and headless steps may both
/// reload); readers stay lock-free.
static WRITERS: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// Count of reloads that stored at least one changed row (dev loop telemetry).
static GENERATION: AtomicU32 = AtomicU32::new(0);

/// How many dev reloads changed the live heat table since startup.
pub fn table_generation() -> u32 {
    GENERATION.load(Ordering::Acquire)
}

/// Number of lock-free heat slots (one per block id) a reload can refresh.
pub fn slot_count() -> usize {
    TABLE.len()
}

const NONE_BITS: u32 = 0x7fc0_0000;

fn opt_bits(v: Option<f32>) -> u32 {
    v.map_or(NONE_BITS, f32::to_bits)
}

fn bits_opt(b: u32) -> Option<f32> {
    let v = f32::from_bits(b);
    (!v.is_nan()).then_some(v)
}

impl Slot {
    fn new(h: Heat) -> Self {
        let s = Self { f: Default::default(), gas: AtomicBool::new(false), air: AtomicBool::new(false), seq: AtomicU32::new(0) };
        s.store_fields(h);
        s
    }

    /// Writes one row under the sequence lock; callers hold `WRITERS`.
    fn store(&self, h: Heat) {
        let s = self.seq.load(Ordering::Relaxed);
        self.seq.store(s.wrapping_add(1), Ordering::Relaxed);
        std::sync::atomic::fence(Ordering::Release);
        self.store_fields(h);
        self.seq.store(s.wrapping_add(2), Ordering::Release);
    }

    fn bits(h: Heat) -> [u32; 8] {
        [
            h.capacity.to_bits(),
            h.conductance.to_bits(),
            opt_bits(h.melt_c),
            opt_bits(h.boil_c),
            opt_bits(h.cool_c),
            opt_bits(h.ignite_c),
            h.fuel.to_bits(),
            h.fusion_k.to_bits(),
        ]
    }

    fn store_fields(&self, h: Heat) {
        for (slot, b) in self.f.iter().zip(Self::bits(h)) {
            slot.store(b, Ordering::Relaxed);
        }
        self.gas.store(h.gas, Ordering::Relaxed);
        self.air.store(h.air, Ordering::Relaxed);
    }

    /// Lock-free read; retries while a reload writes the row. The retry is
    /// bounded: a stalled writer yields the latest fields rather than a hang.
    fn load(&self) -> Heat {
        let mut h = self.load_fields();
        for _ in 0..64 {
            let s1 = self.seq.load(Ordering::Acquire);
            if s1 & 1 == 0 {
                h = self.load_fields();
                std::sync::atomic::fence(Ordering::Acquire);
                if self.seq.load(Ordering::Relaxed) == s1 {
                    return h;
                }
            }
            std::hint::spin_loop();
        }
        h
    }

    fn load_fields(&self) -> Heat {
        let f = |i: usize| self.f[i].load(Ordering::Relaxed);
        Heat {
            capacity: f32::from_bits(f(0)),
            conductance: f32::from_bits(f(1)),
            gas: self.gas.load(Ordering::Relaxed),
            air: self.air.load(Ordering::Relaxed),
            melt_c: bits_opt(f(2)),
            boil_c: bits_opt(f(3)),
            cool_c: bits_opt(f(4)),
            ignite_c: bits_opt(f(5)),
            fuel: f32::from_bits(f(6)),
            fusion_k: f32::from_bits(f(7)),
        }
    }

    fn same(&self, h: Heat) -> bool {
        self.f.iter().zip(Self::bits(h)).all(|(s, b)| s.load(Ordering::Relaxed) == b)
            && self.gas.load(Ordering::Relaxed) == h.gas
            && self.air.load(Ordering::Relaxed) == h.air
    }
}

static TABLE: LazyLock<Vec<Slot>> = LazyLock::new(|| {
    let mut rows = vec![Heat::REFERENCE; ALL_BLOCK_IDS.iter().map(|b| *b as usize + 1).max().unwrap_or(0)];
    for &b in ALL_BLOCK_IDS {
        rows[b as usize] = row(b.material());
    }
    rows.into_iter().map(Slot::new).collect()
});

/// Re-reads the thermal fields of a materials table file (dev loop only).
/// Every row is parsed and checked before any is stored; returns how many
/// blocks changed. The thermal tick keeps its fixed step.
pub fn reload(path: &std::path::Path) -> Result<u32, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    // The parser keeps `&'static` names; a dev reload leaks one file's text.
    let defs = engine_content::parse_material_table(Box::leak(text.into_boxed_str()))?;
    reload_from_defs(&defs).map(|n| u32::try_from(n).unwrap_or(u32::MAX))
}

/// Recomputes the heat factors of already-parsed material rows (the live
/// content table after a dev reload) and stores each changed `Slot` in place.
/// Every row is checked before any is stored; returns how many slots changed.
pub fn reload_from_defs(defs: &[MaterialDef]) -> Result<usize, String> {
    let mut fresh = Vec::with_capacity(defs.len());
    for def in defs {
        let h = row(def);
        let finite = [h.capacity, h.conductance, h.fuel, h.fusion_k].iter().all(|v| v.is_finite())
            && [h.melt_c, h.boil_c, h.cool_c, h.ignite_c].iter().all(|v| v.is_none_or(f32::is_finite));
        if !finite || h.fuel < 0.0 || h.fusion_k < 0.0 {
            return Err(format!("{:?}: thermal fields must be finite and not negative", def.id));
        }
        fresh.push((def.id as usize, h));
    }
    let _writer = WRITERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut changed = 0;
    for (i, h) in fresh {
        let Some(slot) = TABLE.get(i) else { continue };
        if !slot.same(h) {
            slot.store(h);
            changed += 1;
        }
    }
    if changed > 0 {
        GENERATION.fetch_add(1, Ordering::AcqRel);
    }
    Ok(changed)
}

impl Heat {
    const REFERENCE: Self = Self {
        capacity: 1.0,
        conductance: 1.0,
        gas: false,
        air: false,
        melt_c: None,
        boil_c: None,
        cool_c: None,
        ignite_c: None,
        fuel: 0.0,
        fusion_k: 0.0,
    };
}

pub fn of(b: BlockId) -> Heat {
    TABLE.get(b as usize).map_or(Heat::REFERENCE, Slot::load)
}

/// Energy per kelvin of difference crossing the face between `a` and `b`:
/// the two halves in series. Capped so six faces never overshoot either cell.
pub fn conductance(a: Heat, b: Heat) -> f32 {
    conductance_with_delta(a, b, 0.0)
}

/// 0 = default (off), 1 = forced off, 2 = forced on. Set at runtime through
/// `set_thermal_convection` (headless and dev panel switches).
static CONVECTION: AtomicU8 = AtomicU8::new(0);

/// Launch flag `--thermal-convection`, read once: turns the scaled film and
/// the meltwater wake on for the whole session when no dev op has forced it.
fn thermal_convection_flag() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--thermal-convection"))
}

/// Convection-scaled air film (default off: the flat film).
pub fn thermal_convection_enabled() -> bool {
    match CONVECTION.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => thermal_convection_flag(),
    }
}

pub fn set_thermal_convection(on: bool) {
    CONVECTION.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

/// Drained water cells whose six neighbours were woken by the meltwater wake
/// (session total; stays 0 while convection is off).
static MELTWATER_WAKES: AtomicU32 = AtomicU32::new(0);

pub fn note_meltwater_wake() {
    MELTWATER_WAKES.fetch_add(1, Ordering::Relaxed);
}

pub fn meltwater_wakes() -> u32 {
    MELTWATER_WAKES.load(Ordering::Relaxed)
}

/// 0 = unread, 1 = forced off, 2 = forced on, 3 = env off, 4 = env on.
static WARM_AIR_MELT: AtomicU8 = AtomicU8::new(0);

/// Warm-air melt film boost (default off; `VOXEL_THERMAL_WARM_AIR_MELT=1`).
pub fn warm_air_melt_enabled() -> bool {
    match WARM_AIR_MELT.load(Ordering::Relaxed) {
        1 | 3 => false,
        2 | 4 => true,
        _ => {
            // Launch flag `--warm-air-melt` (read once) or the existing env switch.
            let on = std::env::args().skip(1).any(|a| a == "--warm-air-melt")
                || std::env::var("VOXEL_THERMAL_WARM_AIR_MELT").is_ok_and(|v| v.trim() == "1");
            WARM_AIR_MELT.store(if on { 4 } else { 3 }, Ordering::Relaxed);
            on
        }
    }
}

pub fn set_warm_air_melt(on: bool) {
    WARM_AIR_MELT.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

/// 0 = default (off), 1 = forced off, 2 = forced on. Session world rule
/// `stormicewake`: storm cover ticks wake surface ice into thermal activity.
static STORM_ICE_WAKE: AtomicU8 = AtomicU8::new(0);

/// Launch flag `--storm-ice-wake`, read once.
fn storm_ice_wake_flag() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--storm-ice-wake"))
}

/// Storm ticks wake snow-uncovered, warm-air or torch-lit surface ice (default off).
pub fn storm_ice_wake_enabled() -> bool {
    match STORM_ICE_WAKE.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => storm_ice_wake_flag(),
    }
}

pub fn set_storm_ice_wake(on: bool) {
    STORM_ICE_WAKE.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

/// Surface ice cells woken by storm cover ticks (session total; 0 while off).
static STORM_ICE_WAKES: AtomicU32 = AtomicU32::new(0);

pub fn note_storm_ice_wake() {
    STORM_ICE_WAKES.fetch_add(1, Ordering::Relaxed);
}

pub fn storm_ice_wakes() -> u32 {
    STORM_ICE_WAKES.load(Ordering::Relaxed)
}

/// 0 = default (launch flag), 1 = forced off, 2 = forced on.
static SHADED_ICE_WAKE: AtomicU8 = AtomicU8::new(0);

/// Launch flag `--thermal-shaded-ice-wake`, read once.
fn shaded_ice_wake_flag() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--thermal-shaded-ice-wake"))
}

/// Shaded and ground-contact ice wake (default off): warm-chunk ice touching
/// warm ground or shaded air joins the thermal set without sky exposure.
pub fn shaded_ice_wake_enabled() -> bool {
    match SHADED_ICE_WAKE.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => shaded_ice_wake_flag(),
    }
}

pub fn set_shaded_ice_wake(on: bool) {
    SHADED_ICE_WAKE.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

/// A ground face: a solid that is neither gas, a freezing liquid nor a
/// low-melting solid like ice.
pub fn ground_contact(h: Heat) -> bool {
    !h.gas && h.cool_c.is_none() && h.melt_c.is_none_or(|m| m > 100.0)
}

/// Per-step relaxation of buried ice toward the local ambient through a ground
/// face: the open-air rate scaled by the series conductance of the two rows.
pub fn ground_to_ice_rate(ice: Heat, ground: Heat) -> f32 {
    let series = 2.0 * ice.conductance * ground.conductance / (ice.conductance + ground.conductance).max(1e-3);
    (0.002 * series / ice.capacity.max(0.25)).clamp(0.0, 0.01)
}

/// 0/1 = off, 2 = on: world system `warm_substrate_ice_melt` (default off).
static WARM_SUBSTRATE: AtomicU8 = AtomicU8::new(0);

/// Warm-substrate conduction into resting ice (default off).
pub fn warm_substrate_enabled() -> bool {
    WARM_SUBSTRATE.load(Ordering::Relaxed) == 2
}

pub fn set_warm_substrate(on: bool) {
    WARM_SUBSTRATE.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

/// Ground faces an ice cell draws from, in order: below, then four sides.
pub const SUBSTRATE_DIRS: [glam::IVec3; 5] = [
    glam::IVec3::NEG_Y,
    glam::IVec3::NEG_X,
    glam::IVec3::X,
    glam::IVec3::NEG_Z,
    glam::IVec3::Z,
];
/// Share of the gap per second through a unit series conductance.
pub const SUBSTRATE_RATE_PER_S: f32 = 0.6;
/// Most share of the gap one face carries per step.
pub const SUBSTRATE_FACE_MAX: f32 = 0.02;
/// Most share of the warmest gap all faces carry per step.
pub const SUBSTRATE_STEP_MAX: f32 = 0.08;

/// Kelvin a meltable cell `ice` at `ice_c` gains this step of `dt` seconds
/// from ground `faces` (row, temperature) above 0 C and above `ice_c`. The
/// ground is an uncooled reservoir. Bounded per face and per step; pure.
pub fn substrate_gain_c(ice: Heat, ice_c: f32, faces: &[(Heat, f32)], dt: f32) -> f32 {
    if ice.gas || !ice_c.is_finite() || !dt.is_finite() || dt <= 0.0 {
        return 0.0;
    }
    let mut sum = 0.0f32;
    let mut warmest = f32::NEG_INFINITY;
    for &(g, g_c) in faces {
        if !ground_contact(g) || !g_c.is_finite() || g_c <= 0.0 || g_c <= ice_c {
            continue;
        }
        let series = 2.0 * ice.conductance * g.conductance / (ice.conductance + g.conductance).max(1e-3);
        let f = (SUBSTRATE_RATE_PER_S * dt * series / ice.capacity.max(0.25)).min(SUBSTRATE_FACE_MAX);
        sum += f * (g_c - ice_c);
        warmest = warmest.max(g_c);
    }
    if sum <= 0.0 {
        return 0.0;
    }
    sum.min(SUBSTRATE_STEP_MAX * (warmest - ice_c))
}

static SUBSTRATE_WARMED: AtomicU32 = AtomicU32::new(0);

pub fn note_substrate_warmed() {
    SUBSTRATE_WARMED.fetch_add(1, Ordering::Relaxed);
}

/// Cell steps that took a warm-substrate gain, session total.
pub fn substrate_warmed_steps() -> u32 {
    SUBSTRATE_WARMED.load(Ordering::Relaxed)
}

/// Thermal cell steps that ran with a warm-air film boost above 1x.
static WARM_AIR_BOOSTED: AtomicU32 = AtomicU32::new(0);

pub fn note_warm_air_boost() {
    WARM_AIR_BOOSTED.fetch_add(1, Ordering::Relaxed);
}

pub fn warm_air_boosted_steps() -> u32 {
    WARM_AIR_BOOSTED.load(Ordering::Relaxed)
}

/// Film boost for a meltable solid in air warmer than its melt point:
/// 1x at or below 10 K above, rising to 3x at 30 K. Pure.
pub fn warm_air_film_boost(ambient_c: f32, melt_c: f32) -> f32 {
    let d = (ambient_c - melt_c) / 10.0;
    if d.is_finite() { d.clamp(1.0, 3.0) } else { 1.0 }
}

/// 0 = default (off), 1 = forced off, 2 = forced on. Set through `set_solar_thaw`.
static SOLAR_THAW: AtomicU8 = AtomicU8::new(0);

/// Launch flag `--solar-thaw`, read once: turns the rule on for the whole
/// session when no dev op has forced it.
fn solar_thaw_flag() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--solar-thaw"))
}

/// Daytime surface heating of sky-exposed meltable solids (default off).
pub fn solar_thaw_enabled() -> bool {
    match SOLAR_THAW.load(Ordering::Relaxed) {
        2 => true,
        1 => false,
        _ => solar_thaw_flag(),
    }
}

pub fn set_solar_thaw(on: bool) {
    SOLAR_THAW.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

/// Top faces that took a solar film share (session total; stays 0 while off).
static SOLAR_FACES: AtomicU32 = AtomicU32::new(0);

pub fn note_solar_face() {
    SOLAR_FACES.fetch_add(1, Ordering::Relaxed);
}

pub fn solar_faces() -> u32 {
    SOLAR_FACES.load(Ordering::Relaxed)
}

/// Ice cells that melted in a fixed step where they took a solar film share
/// (session total; stays 0 while off).
static SOLAR_MELTS: AtomicU32 = AtomicU32::new(0);

pub fn note_solar_melt() {
    SOLAR_MELTS.fetch_add(1, Ordering::Relaxed);
}

pub fn solar_melts() -> u32 {
    SOLAR_MELTS.load(Ordering::Relaxed)
}

/// 0 = default (on), 1 = forced off, 2 = forced on. Set through
/// `set_ambient_melt` (headless water probe).
static AMBIENT_MELT: AtomicU8 = AtomicU8::new(0);

/// Launch flag `--thermal-ambient-melt`, read once.
fn ambient_melt_flag() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--thermal-ambient-melt"))
}

/// Fixed-step surface warming of air-bordering ice toward a warmer ambient (default on).
pub fn ambient_melt_enabled() -> bool {
    let _ = ambient_melt_flag();
    match AMBIENT_MELT.load(Ordering::Relaxed) {
        2 => true,
        1 => false,
        _ => true,
    }
}

pub fn set_ambient_melt(on: bool) {
    AMBIENT_MELT.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

/// 0 = default (launch flag), 1 = forced off, 2 = forced on; set through
/// `set_ambient_boundary` (headless water probe).
static AMBIENT_BOUNDARY: AtomicU8 = AtomicU8::new(0);
/// Faces where an unrecorded air neighbour acted as a fixed ambient reservoir.
static AMBIENT_BOUNDARY_FACES: AtomicU32 = AtomicU32::new(0);

/// Launch flag `--thermal-ambient-boundary`, read once.
fn ambient_boundary_flag() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--thermal-ambient-boundary"))
}

/// Unrecorded air neighbours hold the local climate ambient during face
/// exchange instead of being chilled and recorded (default off).
pub fn ambient_boundary_enabled() -> bool {
    match AMBIENT_BOUNDARY.load(Ordering::Relaxed) {
        2 => true,
        1 => false,
        _ => ambient_boundary_flag(),
    }
}

pub fn set_ambient_boundary(on: bool) {
    AMBIENT_BOUNDARY.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

/// True when the face to `other` is an ambient boundary: the switch is on,
/// `other` is open air (`MatterState::Vacuum`) and it has no recorded cell.
pub fn ambient_boundary_applies(other: Heat, recorded: bool) -> bool {
    other.air && !recorded && ambient_boundary_enabled()
}

pub fn note_ambient_boundary_face() {
    AMBIENT_BOUNDARY_FACES.fetch_add(1, Ordering::Relaxed);
}

pub fn ambient_boundary_faces() -> u32 {
    AMBIENT_BOUNDARY_FACES.load(Ordering::Relaxed)
}

/// Recorded air released back to the climate ambient by the boundary.
static AMBIENT_BOUNDARY_RECLAIMS: AtomicU32 = AtomicU32::new(0);
/// Probe-only: scratch tick at which the ice-melt probe turns the boundary on
/// (`u32::MAX` = never). Lets the water probe chill air first, then switch.
static AMBIENT_BOUNDARY_PROBE_ON_TICK: AtomicU32 = AtomicU32::new(u32::MAX);

/// With the boundary on, recorded still air colder than the ambient next to a
/// solid that melts below that ambient (a pocket chilled before the switch)
/// is dropped so the face sees the climate ambient again.
pub fn ambient_boundary_reclaims(air_c: f32, ambient_c: f32, melt_c: Option<f32>) -> bool {
    melt_c.is_some_and(|m| ambient_c > m) && air_c < ambient_c
}

pub fn note_ambient_boundary_reclaim() {
    AMBIENT_BOUNDARY_RECLAIMS.fetch_add(1, Ordering::Relaxed);
}

pub fn ambient_boundary_reclaim_count() -> u32 {
    AMBIENT_BOUNDARY_RECLAIMS.load(Ordering::Relaxed)
}

pub fn set_ambient_boundary_probe_on_tick(tick: Option<u32>) {
    AMBIENT_BOUNDARY_PROBE_ON_TICK.store(tick.unwrap_or(u32::MAX), Ordering::Relaxed);
}

/// Probe-only: the scratch ice-melt world turns on the saved world system
/// `ambient_air_boundary` instead of the session switch.
static AMBIENT_BOUNDARY_PROBE_RULE: AtomicBool = AtomicBool::new(false);

pub fn set_ambient_boundary_probe_rule(on: bool) {
    AMBIENT_BOUNDARY_PROBE_RULE.store(on, Ordering::Relaxed);
}

pub fn ambient_boundary_probe_rule() -> bool {
    AMBIENT_BOUNDARY_PROBE_RULE.load(Ordering::Relaxed)
}

pub fn ambient_boundary_probe_on_tick() -> Option<u32> {
    match AMBIENT_BOUNDARY_PROBE_ON_TICK.load(Ordering::Relaxed) {
        u32::MAX => None,
        t => Some(t),
    }
}

/// Share of the gap to the local climate ambient that a recorded air cell
/// bordering a meltable solid closes each fixed thermal step.
pub const AIR_AMBIENT_RELAX: f32 = 0.25;

/// 0 = default (launch flag), 1 = forced off, 2 = forced on; set through
/// `set_air_relax` (headless water probe).
static AIR_RELAX: AtomicU8 = AtomicU8::new(0);
/// Air faces that relaxed toward the ambient under `--thermal-air-relax`.
static AIR_RELAX_FACES: AtomicU32 = AtomicU32::new(0);

/// Launch flag `--thermal-air-relax`, read once.
fn air_relax_flag() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--thermal-air-relax"))
}

/// Recorded still air next to a meltable solid relaxes toward the climate
/// ambient each step, so ice does not stall in a self-cooled pocket (default off).
pub fn air_relax_enabled() -> bool {
    match AIR_RELAX.load(Ordering::Relaxed) {
        2 => true,
        1 => false,
        _ => air_relax_flag(),
    }
}

pub fn set_air_relax(on: bool) {
    AIR_RELAX.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

/// Temperature of an air cell at `air_c` after one relax step toward
/// `ambient_c`; unchanged for non-finite input.
pub fn air_relaxed(air_c: f32, ambient_c: f32) -> f32 {
    if !air_c.is_finite() || !ambient_c.is_finite() {
        return air_c;
    }
    air_c + (ambient_c - air_c) * AIR_AMBIENT_RELAX
}

pub fn note_air_relax_face() {
    AIR_RELAX_FACES.fetch_add(1, Ordering::Relaxed);
}

pub fn air_relax_faces() -> u32 {
    AIR_RELAX_FACES.load(Ordering::Relaxed)
}

/// Air faces relaxed while the exchange with the ice was below the flow floor
/// (the stalled pocket case), under `--thermal-air-relax`.
static AIR_RELAX_STILL_FACES: AtomicU32 = AtomicU32::new(0);

/// Smallest gap to the ambient worth a still-pocket relax write.
pub const AIR_RELAX_STILL_GAP_C: f32 = 0.01;

pub fn note_air_relax_still_face() {
    AIR_RELAX_STILL_FACES.fetch_add(1, Ordering::Relaxed);
}

pub fn air_relax_still_faces() -> u32 {
    AIR_RELAX_STILL_FACES.load(Ordering::Relaxed)
}

/// Share of the gap to the local ambient that a chilled air cell bordering a
/// meltable solid sheds each fixed thermal step when it can sink or spill
/// sideways into open air (buoyant cold-air shedding).
pub const COLD_AIR_SHED_RATE: f32 = 0.15;
/// Smallest chill below the ambient worth a shedding write.
pub const COLD_AIR_SHED_GAP_C: f32 = 0.01;

/// 0 = default (launch flag), 1 = forced off, 2 = forced on (headless probe or
/// session gamerule `coldAirShedding`).
static COLD_AIR_SHED: AtomicU8 = AtomicU8::new(0);
static COLD_AIR_SHED_FACES: AtomicU32 = AtomicU32::new(0);
/// World system `thermal_cold_air_shedding` (default off), set on publish.
static COLD_AIR_SHED_WORLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Launch flag `--thermal-cold-air-shedding`, read once (default off).
fn cold_air_shed_flag() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--thermal-cold-air-shedding"))
}

/// Forced state (probe or gamerule) wins; otherwise the launch flag or the
/// world system `thermal_cold_air_shedding` turns shedding on.
pub fn cold_air_shed_enabled() -> bool {
    match COLD_AIR_SHED.load(Ordering::Relaxed) {
        2 => true,
        1 => false,
        _ => cold_air_shed_flag() || COLD_AIR_SHED_WORLD.load(Ordering::Relaxed),
    }
}

pub fn set_cold_air_shed(on: bool) {
    COLD_AIR_SHED.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

/// World system switch, written by `Systems::publish`.
pub fn set_cold_air_shed_world(on: bool) {
    COLD_AIR_SHED_WORLD.store(on, Ordering::Relaxed);
}

/// World system state as last published (for probes).
pub fn cold_air_shed_world() -> bool {
    COLD_AIR_SHED_WORLD.load(Ordering::Relaxed)
}

/// Raw forced mode (0 = follow flag/world rule) so probes restore it exactly.
pub fn cold_air_shed_mode() -> u8 {
    COLD_AIR_SHED.load(Ordering::Relaxed)
}

pub fn restore_cold_air_shed_mode(mode: u8) {
    COLD_AIR_SHED.store(mode.min(2), Ordering::Relaxed);
}

/// Air at `air_c` after one shedding step: only air colder than `ambient_c`
/// by more than the gap moves; warmer air and non-finite input are unchanged.
pub fn cold_air_shed(air_c: f32, ambient_c: f32) -> Option<f32> {
    if !air_c.is_finite() || !ambient_c.is_finite() || ambient_c - air_c <= COLD_AIR_SHED_GAP_C {
        return None;
    }
    Some(air_c + (ambient_c - air_c) * COLD_AIR_SHED_RATE)
}

pub fn note_cold_air_shed_face() {
    COLD_AIR_SHED_FACES.fetch_add(1, Ordering::Relaxed);
}

pub fn cold_air_shed_faces() -> u32 {
    COLD_AIR_SHED_FACES.load(Ordering::Relaxed)
}

/// Surface gain rate per fixed step: `AMBIENT_MELT_RATE * (ambient - cell)`.
pub const AMBIENT_MELT_RATE: f32 = 0.025;

/// Kelvin to add to a cell at `cell_c` under `ambient_c`: positive only when
/// the ambient is above both the melt point and the cell; 0 for non-finite input.
pub fn ambient_surface_gain(melt_c: Option<f32>, ambient_c: f32, cell_c: f32) -> f32 {
    let Some(melt) = melt_c else { return 0.0 };
    if !ambient_c.is_finite() || !cell_c.is_finite() || melt >= ambient_c || cell_c >= ambient_c {
        return 0.0;
    }
    AMBIENT_MELT_RATE * (ambient_c - cell_c)
}

/// Fixed steps that took an ambient surface gain, and ice cells that melted in
/// such a step (session totals; stay 0 while off).
static AMBIENT_MELT_TICKS: AtomicU32 = AtomicU32::new(0);
static AMBIENT_MELTED: AtomicU32 = AtomicU32::new(0);
static AMBIENT_LAST_TICK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Records one gain at fixed step `tick`; each step counts once.
pub fn note_ambient_gain(tick: u64) {
    let mark = tick.wrapping_add(1);
    if AMBIENT_LAST_TICK.swap(mark, Ordering::Relaxed) != mark {
        AMBIENT_MELT_TICKS.fetch_add(1, Ordering::Relaxed);
    }
}

pub fn note_ambient_melt() {
    AMBIENT_MELTED.fetch_add(1, Ordering::Relaxed);
}

/// (gain ticks, melted cells).
pub fn ambient_melt_counters() -> (u32, u32) {
    (AMBIENT_MELT_TICKS.load(Ordering::Relaxed), AMBIENT_MELTED.load(Ordering::Relaxed))
}

/// 0 = default (off), 1 = forced off, 2 = forced on. Set through
/// `set_meltwater_convection`; the `meltwater_convection` world system also
/// turns it on for one world.
static MELTWATER_CONVECTION: AtomicU8 = AtomicU8::new(0);

/// Session meltwater convection switch (default off, not saved).
pub fn meltwater_convection_enabled() -> bool {
    MELTWATER_CONVECTION.load(Ordering::Relaxed) == 2
}

pub fn set_meltwater_convection(on: bool) {
    MELTWATER_CONVECTION.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

/// Ice-water faces that exchanged through the boosted liquid film
/// (session total; stays 0 while off).
static MELTWATER_BOOSTED: AtomicU32 = AtomicU32::new(0);

pub fn note_meltwater_boost() {
    MELTWATER_BOOSTED.fetch_add(1, Ordering::Relaxed);
}

pub fn meltwater_boosted_faces() -> u32 {
    MELTWATER_BOOSTED.load(Ordering::Relaxed)
}

/// Liquid-film multiplier for an ice face against liquid water.
pub const MELTWATER_FILM: f32 = 2.5;

/// Film multiplier for a meltable solid touching liquid water at `water_c`:
/// `MELTWATER_FILM` when the water is above the melt point, else 1x. Pure.
pub fn meltwater_film_boost(melt_c: Option<f32>, water_c: f32) -> f32 {
    match melt_c {
        Some(m) if water_c.is_finite() && water_c > m => MELTWATER_FILM,
        _ => 1.0,
    }
}

/// Launch flag `--ice-meltwater-convection`, read once (default off): turns
/// meltwater convection on with the wet-face-scaled film below.
pub fn ice_meltwater_convection_flag() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--ice-meltwater-convection"))
}

/// 0 = follow the launch flag, 1 = forced off, 2 = forced on. Only the
/// headless probe sets it, to A/B the wet-face-scaled film in one session.
static MELTWATER_SCALED: AtomicU8 = AtomicU8::new(0);

/// Whether the wet-face-scaled film applies: the probe override if set, else
/// the launch flag (default off).
pub fn meltwater_scaled_enabled() -> bool {
    match MELTWATER_SCALED.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => ice_meltwater_convection_flag(),
    }
}

/// Forces the scaled film on/off (`Some`) or back to the launch flag (`None`).
pub fn set_meltwater_scaled(force: Option<bool>) {
    MELTWATER_SCALED.store(
        match force {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        },
        Ordering::Relaxed,
    );
}

/// Current scaled-film override, for restoring after a probe.
pub fn meltwater_scaled_override() -> Option<bool> {
    match MELTWATER_SCALED.load(Ordering::Relaxed) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// Ice-water faces that exchanged through the wet-face-scaled film (session
/// total; stays 0 while the scaled film is off).
static MELTWATER_SCALED_FACES: AtomicU32 = AtomicU32::new(0);

pub fn note_meltwater_scaled_face() {
    MELTWATER_SCALED_FACES.fetch_add(1, Ordering::Relaxed);
}

pub fn meltwater_scaled_faces() -> u32 {
    MELTWATER_SCALED_FACES.load(Ordering::Relaxed)
}

/// Least and most the wet-face-scaled film can raise `BASE` on an ice-water face.
pub const MELTWATER_FILM_MIN: f32 = 2.0;
pub const MELTWATER_FILM_MAX: f32 = 6.0;

/// Wet-face-scaled film for ice with `wet_faces` neighbouring liquid-water
/// cells above its melt point: 2.0x for one face rising 0.8x per extra face
/// to 6.0x at six; 1x with none. Pure and deterministic.
pub fn meltwater_film_scaled(wet_faces: u32) -> f32 {
    if wet_faces == 0 {
        return 1.0;
    }
    let extra = wet_faces.min(6).saturating_sub(1) as f32;
    (MELTWATER_FILM_MIN + extra * 0.8).min(MELTWATER_FILM_MAX)
}

/// As `conductance_with_delta` for a solid-liquid face, multiplied by a
/// liquid-film boost (clamped 1x..6x; callers without the launch flag pass at
/// most 2.5x) and still capped at `0.16 * capacity`.
pub fn conductance_liquid_film(a: Heat, b: Heat, delta_k: f32, boost: f32) -> f32 {
    let boost = if boost.is_finite() { boost.clamp(1.0, MELTWATER_FILM_MAX) } else { 1.0 };
    if boost <= 1.0 || a.gas || b.gas {
        return conductance_with_delta(a, b, delta_k);
    }
    let series = 2.0 * a.conductance * b.conductance / (a.conductance + b.conductance);
    (BASE * series * boost).min(0.16 * a.capacity.min(b.capacity))
}

/// 0 = default (off), 1 = forced off, 2 = forced on. Set through
/// `set_warm_water_ice_melt` (`/gamerule warmWaterIceMelt`).
static WARM_WATER_ICE_MELT: AtomicU8 = AtomicU8::new(0);

/// Launch flag `--warm-water-ice-melt`, read once.
fn warm_water_ice_melt_flag() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--warm-water-ice-melt"))
}

/// Warm-liquid contact conduction into meltable solids (default off).
pub fn warm_water_ice_melt_enabled() -> bool {
    match WARM_WATER_ICE_MELT.load(Ordering::Relaxed) {
        2 => true,
        1 => false,
        _ => warm_water_ice_melt_flag(),
    }
}

pub fn set_warm_water_ice_melt(on: bool) {
    WARM_WATER_ICE_MELT.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

/// Wet-ice melt-tick A/B probe for the warm-water contact switch.
pub use super::thermal::probe_warm_water_ice_melt;

/// Raw switch state (0 default, 1 forced off, 2 forced on), for probes that restore it.
pub fn warm_water_ice_melt_state() -> u8 {
    WARM_WATER_ICE_MELT.load(Ordering::Relaxed)
}

/// Restores a state read by `warm_water_ice_melt_state`; values above 2 clear to default.
pub fn restore_warm_water_ice_melt(state: u8) {
    WARM_WATER_ICE_MELT.store(if state <= 2 { state } else { 0 }, Ordering::Relaxed);
}

/// Contact multiplier for a warm liquid against a meltable solid.
pub const WARM_WATER_CONTACT: f32 = 4.0;

/// Faces that exchanged through the warm-liquid contact multiplier (session total).
static WARM_WATER_FACES: AtomicU32 = AtomicU32::new(0);

pub fn note_warm_water_face() {
    WARM_WATER_FACES.fetch_add(1, Ordering::Relaxed);
}

pub fn warm_water_contact_faces() -> u32 {
    WARM_WATER_FACES.load(Ordering::Relaxed)
}

/// Ice cells that melted in a fixed step where a warm-liquid contact face
/// exchanged (session total; stays 0 while the switch is off).
static WARM_WATER_MELTS: AtomicU32 = AtomicU32::new(0);

pub fn note_warm_water_melt() {
    WARM_WATER_MELTS.fetch_add(1, Ordering::Relaxed);
}

pub fn warm_water_melts() -> u32 {
    WARM_WATER_MELTS.load(Ordering::Relaxed)
}

/// `WARM_WATER_CONTACT` when one side is a non-gas liquid warmer than the
/// other side's melt point and the other side is a meltable non-liquid solid;
/// else 1x. Symmetric in (a, b). Pure.
pub fn warm_water_contact_multiplier(
    a: Heat,
    a_liquid: bool,
    a_c: f32,
    b: Heat,
    b_liquid: bool,
    b_c: f32,
) -> f32 {
    let one_way = |liq: Heat, liq_is: bool, liq_c: f32, sol: Heat, sol_is_liquid: bool| -> bool {
        liq_is
            && !liq.gas
            && !sol.gas
            && !sol_is_liquid
            && liq_c.is_finite()
            && sol.melt_c.is_some_and(|m| liq_c > m)
    };
    if one_way(a, a_liquid, a_c, b, b_liquid) || one_way(b, b_liquid, b_c, a, a_liquid) {
        WARM_WATER_CONTACT
    } else {
        1.0
    }
}

/// As `conductance_with_delta`, times a contact multiplier clamped to
/// 1x..`WARM_WATER_CONTACT`, still capped at `0.16 * capacity`.
pub fn conductance_warm_contact(a: Heat, b: Heat, delta_k: f32, mult: f32) -> f32 {
    let mult = if mult.is_finite() { mult.clamp(1.0, WARM_WATER_CONTACT) } else { 1.0 };
    if mult <= 1.0 || a.gas || b.gas {
        return conductance_with_delta(a, b, delta_k);
    }
    let series = 2.0 * a.conductance * b.conductance / (a.conductance + b.conductance);
    (BASE * series * mult).min(0.16 * a.capacity.min(b.capacity))
}

/// 0 = default (off), 1 = forced off, 2 = forced on. Set through `set_freeze_surface_water`.
static FREEZE_SURFACE_WATER: AtomicU8 = AtomicU8::new(0);

/// Launch flag `--freeze-surface-water`, read once: turns the rule on for the
/// whole session when no dev op has forced it.
fn freeze_surface_water_flag() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--freeze-surface-water"))
}

/// Open-topped water cools toward sub-zero air instead of its 1 °C floor (default off).
pub fn freeze_surface_water_enabled() -> bool {
    match FREEZE_SURFACE_WATER.load(Ordering::Relaxed) {
        2 => true,
        1 => false,
        _ => freeze_surface_water_flag(),
    }
}

pub fn set_freeze_surface_water(on: bool) {
    FREEZE_SURFACE_WATER.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

/// Extra air-film multiplier on the sunlit top face of a meltable solid in air
/// warmer than its melt point: 0 when off, unlit or not warm; up to +1 at 10 K
/// above. Callers add it to the film boost, so `conductance_boosted` still caps
/// the face at `0.16 * capacity`. Pure apart from the switch.
pub fn solar_film_gain(h: Heat, ambient_c: f32, sky_lit: bool) -> f32 {
    if !solar_thaw_enabled() {
        return 0.0;
    }
    solar_film_gain_on(h, ambient_c, sky_lit)
}

/// `solar_film_gain` with the switch already checked by the caller
/// (`--solar-thaw` or the `solar_ice_melt` world system). Pure.
pub fn solar_film_gain_on(h: Heat, ambient_c: f32, sky_lit: bool) -> f32 {
    let Some(melt) = h.melt_c else { return 0.0 };
    if !sky_lit || h.gas || melt >= ambient_c {
        return 0.0;
    }
    let g = (ambient_c - melt) / 10.0;
    if g.is_finite() { g.clamp(0.0, 1.0) } else { 0.0 }
}

/// Kelvin per fixed step a reference-capacity meltable solid gains from direct
/// clear-sky noon sun at full sky exposure.
const SOLAR_SHORTWAVE_GAIN_K: f32 = 0.05;

/// Direct solar shortwave gain (K per fixed step, before capacity) for a
/// sky-exposed meltable solid: 0 with no sky light or air not above the melt
/// point; scales with sky exposure (`sky_light` 0..=15), cloud
/// (`1 - 0.75 * cloud`) and air warmth (full at 10 K above). Bounded by
/// `SOLAR_SHORTWAVE_GAIN_K`. Pure; the caller checks `--ice-solar-shortwave-melt`.
pub fn solar_shortwave_ice_gain(sky_light: u8, cloud: f32, ambient_c: f32, melt_c: f32) -> f32 {
    if sky_light == 0 || !ambient_c.is_finite() || !melt_c.is_finite() || ambient_c <= melt_c {
        return 0.0;
    }
    let cloud = if cloud.is_finite() { cloud.clamp(0.0, 1.0) } else { 0.0 };
    let exposure = f32::from(sky_light.min(15)) / 15.0;
    let warmth = ((ambient_c - melt_c) / 10.0).clamp(0.0, 1.0);
    let g = SOLAR_SHORTWAVE_GAIN_K * exposure * (1.0 - 0.75 * cloud) * warmth;
    if g.is_finite() { g.clamp(0.0, SOLAR_SHORTWAVE_GAIN_K) } else { 0.0 }
}

static SOLAR_SHORTWAVE_WARMED: AtomicU32 = AtomicU32::new(0);
static SOLAR_SHORTWAVE_MELTED: AtomicU32 = AtomicU32::new(0);

pub fn note_solar_shortwave_warmed() {
    SOLAR_SHORTWAVE_WARMED.fetch_add(1, Ordering::Relaxed);
}

pub fn note_solar_shortwave_melt() {
    SOLAR_SHORTWAVE_MELTED.fetch_add(1, Ordering::Relaxed);
}

/// (cell steps warmed by direct sun, sun-warmed cells that melted), session totals.
pub fn solar_shortwave_counters() -> (u32, u32) {
    (SOLAR_SHORTWAVE_WARMED.load(Ordering::Relaxed), SOLAR_SHORTWAVE_MELTED.load(Ordering::Relaxed))
}

/// 0 = default (launch flag), 1 = forced off, 2 = forced on. Set through
/// `set_longwave_sky_melt` (headless water probe).
static LONGWAVE_SKY_MELT: AtomicU8 = AtomicU8::new(0);
static LONGWAVE_SKY_WARMED: AtomicU32 = AtomicU32::new(0);
static LONGWAVE_SKY_MELTED: AtomicU32 = AtomicU32::new(0);

/// Launch flag `--thermal-longwave-sky-melt`, read once.
fn longwave_sky_melt_flag() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--thermal-longwave-sky-melt"))
}

/// Downwelling longwave sky warming of sky-exposed meltable solids (default off).
pub fn longwave_sky_melt_enabled() -> bool {
    match LONGWAVE_SKY_MELT.load(Ordering::Relaxed) {
        2 => true,
        1 => false,
        _ => longwave_sky_melt_flag(),
    }
}

pub fn set_longwave_sky_melt(on: bool) {
    LONGWAVE_SKY_MELT.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

/// Share of `BASE` a reference-capacity solid gains per fixed step from the
/// sky at a full 10 K below ambient.
const LONGWAVE_SKY_SHARE: f32 = 0.5;

/// Kelvin a sky-exposed solid `heat` at `cell_c` gains this fixed step from
/// downwelling longwave sky radiation in `ambient_c` air: `BASE * share *
/// clamp((ambient - cell) / 10, 0, 1) / capacity`; 0 for gases, non-meltable
/// rows, non-finite input or cells not below ambient. Works in shade (no sun
/// term). Bounded by `BASE * share / 0.25` and pure.
pub fn longwave_sky_gain(heat: Heat, cell_c: f32, ambient_c: f32) -> f32 {
    if heat.gas || heat.melt_c.is_none() || !cell_c.is_finite() || !ambient_c.is_finite() || cell_c >= ambient_c {
        return 0.0;
    }
    let deficit = ((ambient_c - cell_c) / 10.0).clamp(0.0, 1.0);
    let g = BASE * LONGWAVE_SKY_SHARE * deficit / heat.capacity.max(0.25);
    if g.is_finite() { g.max(0.0) } else { 0.0 }
}

pub fn note_longwave_sky_warmed() {
    LONGWAVE_SKY_WARMED.fetch_add(1, Ordering::Relaxed);
}

pub fn note_longwave_sky_melt() {
    LONGWAVE_SKY_MELTED.fetch_add(1, Ordering::Relaxed);
}

/// (cell steps warmed by the sky, sky-warmed cells that melted), session totals.
pub fn longwave_sky_counters() -> (u32, u32) {
    (LONGWAVE_SKY_WARMED.load(Ordering::Relaxed), LONGWAVE_SKY_MELTED.load(Ordering::Relaxed))
}

/// 0 = default (launch flag), 1 = forced off, 2 = forced on. Set through
/// `set_ambient_radiation` (headless water probe).
static AMBIENT_RADIATION: AtomicU8 = AtomicU8::new(0);
static AMBIENT_RADIATION_WARMED: AtomicU32 = AtomicU32::new(0);
static AMBIENT_RADIATION_MELTED: AtomicU32 = AtomicU32::new(0);
/// Radiative heat added, in milli-kelvin summed over cell steps.
static AMBIENT_RADIATION_MILLI_K: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Launch flag `--thermal-ambient-radiation`, read once.
fn ambient_radiation_flag() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--thermal-ambient-radiation"))
}

/// Ambient longwave exchange on every air face of meltable solids, with or
/// without open sky (default off keeps the old thermal step).
pub fn ambient_radiation_enabled() -> bool {
    match AMBIENT_RADIATION.load(Ordering::Relaxed) {
        2 => true,
        1 => false,
        _ => ambient_radiation_flag(),
    }
}

pub fn set_ambient_radiation(on: bool) {
    AMBIENT_RADIATION.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

/// Linearised radiative conductance per air face, as a share of `AIR_FILM`.
const AMBIENT_RADIATION_FILM_SHARE: f32 = 0.5;
/// Most kelvin one fixed step can add, as a multiple of `BASE`.
const AMBIENT_RADIATION_MAX_BASE: f32 = 10.0;

/// Kelvin a meltable solid `heat` at `cell_c` with `air_faces` (0..=6) air
/// neighbours gains this fixed step from `ambient_c` surroundings:
/// `h_rad * faces * (ambient - cell) / capacity`, `h_rad = AIR_FILM * share`,
/// clamped to `BASE * 10` and to the gap to ambient. 0 for gases, rows without
/// a melt point, ambient not above the melt point, cells not below ambient or
/// non-finite input. Pure.
pub fn ambient_radiation_gain(heat: Heat, cell_c: f32, ambient_c: f32, air_faces: u32) -> f32 {
    let Some(melt) = heat.melt_c else { return 0.0 };
    if heat.gas || air_faces == 0 || !cell_c.is_finite() || !ambient_c.is_finite() || ambient_c <= melt || cell_c >= ambient_c {
        return 0.0;
    }
    let h_rad = AIR_FILM * AMBIENT_RADIATION_FILM_SHARE * air_faces.min(6) as f32;
    let gap = ambient_c - cell_c;
    let g = (h_rad * gap / heat.capacity.max(0.25)).min(BASE * AMBIENT_RADIATION_MAX_BASE).min(gap);
    if g.is_finite() { g.max(0.0) } else { 0.0 }
}

/// Records one radiative gain of `gain_k` kelvin on one cell.
pub fn note_ambient_radiation(gain_k: f32) {
    AMBIENT_RADIATION_WARMED.fetch_add(1, Ordering::Relaxed);
    let milli = (gain_k.max(0.0) * 1000.0).round();
    if milli.is_finite() {
        AMBIENT_RADIATION_MILLI_K.fetch_add(milli as u64, Ordering::Relaxed);
    }
}

pub fn note_ambient_radiation_melt() {
    AMBIENT_RADIATION_MELTED.fetch_add(1, Ordering::Relaxed);
}

/// (cell steps warmed, warmed cells that melted, milli-kelvin added), session totals.
pub fn ambient_radiation_counters() -> (u32, u32, u64) {
    (
        AMBIENT_RADIATION_WARMED.load(Ordering::Relaxed),
        AMBIENT_RADIATION_MELTED.load(Ordering::Relaxed),
        AMBIENT_RADIATION_MILLI_K.load(Ordering::Relaxed),
    )
}

/// 0 = default (off), 1 = forced off, 2 = forced on. Set through
/// `set_convective_air_film` (headless water probe).
static CONVECTIVE_AIR_FILM: AtomicU8 = AtomicU8::new(0);

/// Launch flag `--thermal-convective-air-film`, read once.
fn convective_air_film_flag() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--thermal-convective-air-film"))
}

/// Free-convection air film over warm-faced meltable solids (default off).
pub fn convective_air_film_enabled() -> bool {
    match CONVECTIVE_AIR_FILM.load(Ordering::Relaxed) {
        2 => true,
        1 => false,
        _ => convective_air_film_flag(),
    }
}

pub fn set_convective_air_film(on: bool) {
    CONVECTIVE_AIR_FILM.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

/// Free-convection film multiplier for the face between `a` and `b`, where
/// `delta_k` is `t_a - t_b`: `1 + ((t_air - t_solid) / 8).clamp(0, 4)` when a
/// warmer air cell faces a cooler meltable solid, else 1x. Symmetric in the
/// pair, so lattice order does not change the result. Pure apart from the switch.
pub fn free_convection_multiplier(a: Heat, b: Heat, delta_k: f32) -> f32 {
    if !delta_k.is_finite() || !convective_air_film_enabled() {
        return 1.0;
    }
    let air_minus_solid = if a.air && !b.gas && b.melt_c.is_some() {
        delta_k
    } else if b.air && !a.gas && a.melt_c.is_some() {
        -delta_k
    } else {
        return 1.0;
    };
    let mult = 1.0 + (air_minus_solid / 8.0).clamp(0.0, 4.0);
    if mult > 1.0 {
        CONVECTIVE_FILM_FACES.fetch_add(1, Ordering::Relaxed);
    }
    mult
}

/// 0 = default (launch flag), 1 = forced off, 2 = forced on. Set through
/// `set_thermal_wet_melt_ramp` (session gamerule `wetMeltRamp`).
static WET_MELT_RAMP: AtomicU8 = AtomicU8::new(0);
/// Air faces that took a wet-melt ramp boost (> 1x), session total.
static WET_MELT_RAMP_FACES: AtomicU32 = AtomicU32::new(0);
/// Wet-film multiplier at 100% latent melt progress.
const WET_MELT_RAMP_MAX: f32 = 2.5;

/// Launch flag `--thermal-wet-melt-ramp`, read once.
fn thermal_wet_melt_ramp_flag() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--thermal-wet-melt-ramp"))
}

/// Wet-melt surface conductance ramp (default off).
pub fn thermal_wet_melt_ramp_enabled() -> bool {
    match WET_MELT_RAMP.load(Ordering::Relaxed) {
        2 => true,
        1 => false,
        _ => thermal_wet_melt_ramp_flag(),
    }
}

pub fn set_thermal_wet_melt_ramp(on: bool) {
    WET_MELT_RAMP.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

pub fn thermal_wet_melt_ramp_faces() -> u32 {
    WET_MELT_RAMP_FACES.load(Ordering::Relaxed)
}

/// Wet-film multiplier for a meltable solid at `cell_c` holding `store` of
/// latent heat: 1x at 0% of `fusion_k`, linear to 2.5x at 100%. 1x when the
/// switch is off, the cell is not at `melt_c`, or inputs are not finite.
/// Pure apart from the switch, so every fixed step gives the same result.
pub fn wet_melt_ramp_multiplier(h: Heat, cell_c: f32, store: f32) -> f32 {
    if !thermal_wet_melt_ramp_enabled() || h.gas || h.fusion_k <= 0.0 || !store.is_finite() || store <= 0.0 {
        return 1.0;
    }
    let Some(melt) = h.melt_c else { return 1.0 };
    if !cell_c.is_finite() || (cell_c - melt).abs() > 1.0e-3 {
        return 1.0;
    }
    let progress = (store / h.fusion_k).clamp(0.0, 1.0);
    1.0 + (WET_MELT_RAMP_MAX - 1.0) * progress
}

/// `k` (an air-face conductance) times the wet-melt multiplier, held under
/// the same per-step stability cap as `conductance_with_delta`.
pub fn conductance_wet_melt(a: Heat, b: Heat, k: f32, mult: f32) -> f32 {
    if !mult.is_finite() || mult <= 1.0 || !((a.air && !b.gas) || (b.air && !a.gas)) {
        return k;
    }
    WET_MELT_RAMP_FACES.fetch_add(1, Ordering::Relaxed);
    (k * mult.min(WET_MELT_RAMP_MAX)).min(0.16 * a.capacity.min(b.capacity)).max(k)
}

/// 0 = default (launch flag), 1 = forced off, 2 = forced on. Set through
/// `set_weather_air_film` (headless water probe).
static WEATHER_AIR_FILM: AtomicU8 = AtomicU8::new(0);

/// Launch flag `--thermal-convective-film`, read once.
fn weather_air_film_flag() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--thermal-convective-film"))
}

/// Wind- and rain-driven air film over meltable solids in warm air (default off).
pub fn weather_air_film_enabled() -> bool {
    match WEATHER_AIR_FILM.load(Ordering::Relaxed) {
        2 => true,
        1 => false,
        _ => weather_air_film_flag(),
    }
}

pub fn set_weather_air_film(on: bool) {
    WEATHER_AIR_FILM.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

/// Most a wind- and rain-stirred film can raise `AIR_FILM`.
const WEATHER_FILM_MAX: f32 = 3.5;

/// Air-film multiplier for a meltable solid `h` in air at `ambient_c`, fed by
/// the fixed-step wind and rain shares (0..1): `1 + 1.5 wind + 1.0 rain`,
/// clamped 1x..3.5x, only when the air is warmer than the melt point. 1x when
/// off, cold, gaseous or not meltable. Pure apart from the switch.
pub fn weather_film_multiplier(h: Heat, ambient_c: f32, wind: f32, rain: f32) -> f32 {
    if !weather_air_film_enabled() {
        return 1.0;
    }
    weather_film_multiplier_on(h, ambient_c, wind, rain)
}

/// `weather_film_multiplier` with the switch already checked. Pure.
pub fn weather_film_multiplier_on(h: Heat, ambient_c: f32, wind: f32, rain: f32) -> f32 {
    let Some(melt) = h.melt_c else { return 1.0 };
    if h.gas || !ambient_c.is_finite() || ambient_c <= melt {
        return 1.0;
    }
    let share = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    (1.0 + 1.5 * share(wind) + share(rain)).clamp(1.0, WEATHER_FILM_MAX)
}

/// World system `thermal_wind_convection` (saved, default off), mirrored here
/// by the thermal step so the film needs no world handle.
static THERMAL_WIND_CONVECTION: AtomicBool = AtomicBool::new(false);
/// Surface wind speed at a fixed-step wind share of 1, m/s.
const WIND_SHARE_FULL_MPS: f32 = 12.0;

pub fn set_thermal_wind_convection(on: bool) {
    THERMAL_WIND_CONVECTION.store(on, Ordering::Relaxed);
}

pub fn thermal_wind_convection_enabled() -> bool {
    THERMAL_WIND_CONVECTION.load(Ordering::Relaxed)
}

/// Fixed-step wind share (0..1) as a surface wind speed in m/s. Pure.
pub fn wind_share_to_mps(share: f32) -> f32 {
    if share.is_finite() { share.clamp(0.0, 1.0) * WIND_SHARE_FULL_MPS } else { 0.0 }
}

/// Forced-convection film multiplier `1 + (wind_mps / 6).clamp(0, 2)`; 1x for
/// non-finite input. Pure.
pub fn wind_film_multiplier(wind_mps: f32) -> f32 {
    if !wind_mps.is_finite() {
        return 1.0;
    }
    1.0 + (wind_mps / 6.0).clamp(0.0, 2.0)
}

/// Cell steps where the `thermal_wind_convection` film was above 1x.
static WIND_FILM_BOOSTED: AtomicU32 = AtomicU32::new(0);

pub fn note_wind_film_boost() {
    WIND_FILM_BOOSTED.fetch_add(1, Ordering::Relaxed);
}

pub fn wind_film_boosted_steps() -> u32 {
    WIND_FILM_BOOSTED.load(Ordering::Relaxed)
}

/// Effective air-solid film conductance at `wind_mps`: `AIR_FILM` times
/// `wind_film_multiplier` when `thermal_wind_convection` is on, else `AIR_FILM`.
pub fn wind_air_film(wind_mps: f32) -> f32 {
    if thermal_wind_convection_enabled() { AIR_FILM * wind_film_multiplier(wind_mps) } else { AIR_FILM }
}

/// Probe override for world rule `thermal_ice_corner_boost`: 0 = use the
/// world rule, 1 = forced off, 2 = forced on.
static ICE_CORNER_BOOST_FORCE: AtomicU8 = AtomicU8::new(0);
/// Cell steps where the corner boost raised the air film above 1x.
static ICE_CORNER_BOOSTED: AtomicU32 = AtomicU32::new(0);

/// `Some` forces the corner boost on/off (probes), `None` returns to the rule.
pub fn set_ice_corner_boost_force(force: Option<bool>) {
    let v = match force {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    };
    ICE_CORNER_BOOST_FORCE.store(v, Ordering::Relaxed);
}

pub fn ice_corner_boost_force() -> Option<bool> {
    match ICE_CORNER_BOOST_FORCE.load(Ordering::Relaxed) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// Air-film multiplier for a melting solid by its count of warm-air faces:
/// 1x at 0-1 faces, ramping linearly by 0.25 per face to 2x at 5-6 faces. Pure.
pub fn air_exposure_face_boost(exposed_air_faces: u8) -> f32 {
    let extra = exposed_air_faces.clamp(1, 5) - 1;
    1.0 + 0.25 * f32::from(extra)
}

pub fn note_ice_corner_boost() {
    ICE_CORNER_BOOSTED.fetch_add(1, Ordering::Relaxed);
}

pub fn ice_corner_boosted_steps() -> u32 {
    ICE_CORNER_BOOSTED.load(Ordering::Relaxed)
}

/// As `conductance_boosted`, times the weather film multiplier `weather`
/// (clamped 1x..3.5x) on an air face only; still capped at `0.16 * capacity`.
/// `weather` 1x returns `conductance_boosted` unchanged.
pub fn conductance_weather(a: Heat, b: Heat, delta_k: f32, film_boost: f32, weather: f32) -> f32 {
    let base = conductance_boosted(a, b, delta_k, film_boost);
    let weather = if weather.is_finite() { weather.clamp(1.0, WEATHER_FILM_MAX) } else { 1.0 };
    if weather <= 1.0 || !((a.air && !b.gas) || (b.air && !a.gas)) {
        return base;
    }
    WEATHER_FILM_FACES.fetch_add(1, Ordering::Relaxed);
    (base * weather).min(0.16 * a.capacity.min(b.capacity))
}

/// 0 = default (launch flag), 1 = forced off, 2 = forced on.
static EXPOSED_FILM: AtomicU8 = AtomicU8::new(0);

/// Launch flag `--thermal-exposed-film`, read once.
fn exposed_film_flag() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--thermal-exposed-film"))
}

/// Exposed-face air-film scaling for meltable solids (default off).
pub fn exposed_film_enabled() -> bool {
    match EXPOSED_FILM.load(Ordering::Relaxed) {
        2 => true,
        1 => false,
        _ => exposed_film_flag(),
    }
}

pub fn set_exposed_film(on: bool) {
    EXPOSED_FILM.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

/// Air-film multiplier for a meltable solid with `air_faces` warm-air faces:
/// `(1 + 0.35 (air_faces - 1)).min(2.75)` from two faces up, else 1x. Pure.
pub fn exposed_air_film_scale(air_faces: u32) -> f32 {
    if air_faces < 2 {
        return 1.0;
    }
    (1.0 + 0.35 * (air_faces - 1) as f32).min(2.75)
}

/// `conductance` on an air face times the exposed-face `scale`, still capped
/// at `0.16 * capacity`; non-air faces and `scale <= 1` return it unchanged.
pub fn conductance_exposed(a: Heat, b: Heat, conductance: f32, scale: f32) -> f32 {
    if !(scale > 1.0) || !((a.air && !b.gas) || (b.air && !a.gas)) {
        return conductance;
    }
    EXPOSED_FILM_FACES.fetch_add(1, Ordering::Relaxed);
    (conductance * scale.min(2.75)).min(0.16 * a.capacity.min(b.capacity))
}

/// One-face buried ice at 25 °C (stone around, one air cell above), shaded
/// wake on: (melt tick, enrolled tick, melted into water). Probe only.
pub fn probe_one_face_ice_melt() -> (Option<u64>, Option<u64>, bool) {
    super::thermal::probe_one_face_ice_melt()
}

/// Air faces that took an exposed-face film multiplier (> 1x).
static EXPOSED_FILM_FACES: AtomicU32 = AtomicU32::new(0);

pub fn exposed_film_faces() -> u32 {
    EXPOSED_FILM_FACES.load(Ordering::Relaxed)
}

/// Air faces that took a weather film multiplier (> 1x).
static WEATHER_FILM_FACES: AtomicU32 = AtomicU32::new(0);

pub fn weather_air_film_faces() -> u32 {
    WEATHER_FILM_FACES.load(Ordering::Relaxed)
}

/// Ice cells that melted in a fixed step where the weather air film stirred
/// one of their air faces (session total; stays 0 while off).
static WEATHER_FILM_MELTS: AtomicU32 = AtomicU32::new(0);

pub fn note_weather_film_melt() {
    WEATHER_FILM_MELTS.fetch_add(1, Ordering::Relaxed);
}

pub fn weather_air_film_melts() -> u32 {
    WEATHER_FILM_MELTS.load(Ordering::Relaxed)
}

/// Meltable-solid cell steps in warm air that the weather film skipped
/// because the cell sits below the weather line (caves); stays 0 while off.
static WEATHER_FILM_SHELTERED: AtomicU32 = AtomicU32::new(0);

pub fn note_weather_film_sheltered() {
    WEATHER_FILM_SHELTERED.fetch_add(1, Ordering::Relaxed);
}

pub fn weather_air_film_sheltered() -> u32 {
    WEATHER_FILM_SHELTERED.load(Ordering::Relaxed)
}

/// Rain-washed film on sky-exposed ice in warm rain: replaces still `AIR_FILM`
/// at full rain share.
const RAIN_FILM: f32 = 0.35;

/// 0 = default (launch flag), 1 = forced off, 2 = forced on.
static RAIN_MELT: AtomicU8 = AtomicU8::new(0);

/// Launch flag `--thermal-rain-melt`, read once.
fn rain_melt_flag() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--thermal-rain-melt"))
}

/// Warm-rain film on sky-exposed meltable solids (default off keeps `AIR_FILM`).
pub fn rain_melt_enabled() -> bool {
    match RAIN_MELT.load(Ordering::Relaxed) {
        2 => true,
        1 => false,
        _ => rain_melt_flag(),
    }
}

pub fn set_rain_melt(on: bool) {
    RAIN_MELT.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

/// 0 = default (launch flag), 1 = forced off, 2 = forced on.
static BLOCK_LIGHT_MELT: AtomicU8 = AtomicU8::new(0);
static BLOCK_LIGHT_WARMED: AtomicU32 = AtomicU32::new(0);
static BLOCK_LIGHT_MELTED: AtomicU32 = AtomicU32::new(0);

/// Launch flag `--thermal-block-light-melt`, read once.
fn block_light_melt_flag() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--thermal-block-light-melt"))
}

/// Block-light radiative warming of meltable solids (default off).
pub fn block_light_melt_enabled() -> bool {
    match BLOCK_LIGHT_MELT.load(Ordering::Relaxed) {
        2 => true,
        1 => false,
        _ => block_light_melt_flag(),
    }
}

pub fn set_block_light_melt(on: bool) {
    BLOCK_LIGHT_MELT.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

/// Kelvin per fixed step a reference-capacity cell gains at block light 15.
const BLOCK_LIGHT_GAIN_K: f32 = 0.1;

/// Kelvin a meltable solid `h` gains this fixed step from block light `light`
/// (0..15): `BLOCK_LIGHT_GAIN_K * (light - 10) / 5 / capacity`, 0 below light
/// 11, for gases or materials without a melt point. Bounded and pure.
pub fn block_light_gain(h: Heat, light: u8) -> f32 {
    if h.gas || h.melt_c.is_none() || light < 11 {
        return 0.0;
    }
    let share = (f32::from(light.min(15)) - 10.0) / 5.0;
    BLOCK_LIGHT_GAIN_K * share / h.capacity.max(0.25)
}

pub fn note_block_light_warmed() {
    BLOCK_LIGHT_WARMED.fetch_add(1, Ordering::Relaxed);
}

pub fn note_block_light_melt() {
    BLOCK_LIGHT_MELTED.fetch_add(1, Ordering::Relaxed);
}

/// (cell steps warmed by block light, lit cells that melted), session totals.
pub fn block_light_melt_counters() -> (u32, u32) {
    (BLOCK_LIGHT_WARMED.load(Ordering::Relaxed), BLOCK_LIGHT_MELTED.load(Ordering::Relaxed))
}

/// Most the rain film can raise `AIR_FILM` (`RAIN_FILM / AIR_FILM`).
const RAIN_FILM_MAX: f32 = RAIN_FILM / AIR_FILM;

/// Film multiplier for a sky-exposed meltable solid `h` in rain share `rain`
/// (0..1) at `ambient_c`: scales `AIR_FILM` toward `RAIN_FILM` linearly with
/// the share, only above 0 C and above the melt point. 1x otherwise. Pure.
pub fn rain_film_multiplier_on(h: Heat, ambient_c: f32, rain: f32) -> f32 {
    let Some(melt) = h.melt_c else { return 1.0 };
    if h.gas || !ambient_c.is_finite() || ambient_c <= 0.0 || ambient_c <= melt {
        return 1.0;
    }
    let share = if rain.is_finite() { rain.clamp(0.0, 1.0) } else { 0.0 };
    (1.0 + (RAIN_FILM_MAX - 1.0) * share).clamp(1.0, RAIN_FILM_MAX)
}

/// `conductance_boosted` on an air face times the rain film multiplier
/// (clamped 1x..7x), still capped at `0.16 * capacity`.
pub fn conductance_rain(a: Heat, b: Heat, delta_k: f32, film_boost: f32, rain_mult: f32) -> f32 {
    let base = conductance_boosted(a, b, delta_k, film_boost);
    let mult = if rain_mult.is_finite() { rain_mult.clamp(1.0, RAIN_FILM_MAX) } else { 1.0 };
    if mult <= 1.0 || !((a.air && !b.gas) || (b.air && !a.gas)) {
        return base;
    }
    RAIN_FILM_FACES.fetch_add(1, Ordering::Relaxed);
    (base * mult).min(0.16 * a.capacity.min(b.capacity))
}

/// Top air faces that took a rain film multiplier (> 1x).
static RAIN_FILM_FACES: AtomicU32 = AtomicU32::new(0);

pub fn rain_film_faces() -> u32 {
    RAIN_FILM_FACES.load(Ordering::Relaxed)
}

/// Ice cells that melted in a fixed step where the warm-rain film washed
/// their top air face (session total; stays 0 while off).
static RAIN_FILM_MELTS: AtomicU32 = AtomicU32::new(0);

pub fn note_rain_film_melt() {
    RAIN_FILM_MELTS.fetch_add(1, Ordering::Relaxed);
}

pub fn rain_film_melts() -> u32 {
    RAIN_FILM_MELTS.load(Ordering::Relaxed)
}

/// Face exchanges that took a free-convection film boost (> 1x), only
/// counted while the switch is on.
static CONVECTIVE_FILM_FACES: AtomicU32 = AtomicU32::new(0);

pub fn convective_air_film_faces() -> u32 {
    CONVECTIVE_FILM_FACES.load(Ordering::Relaxed)
}

/// Air film for an air face: `AIR_FILM`, scaled by the convection and
/// free-convection switches when they are on.
fn air_film(a: Heat, b: Heat, delta_k: f32) -> f32 {
    let film = if thermal_convection_enabled() { AIR_FILM * convection_multiplier(delta_k) } else { AIR_FILM };
    film * free_convection_multiplier(a, b, delta_k) * natural_convection_multiplier(a, b, delta_k)
}

/// World system `natural_convection_film` (saved, default off), mirrored here
/// by the thermal step so the film needs no world handle.
static NATURAL_CONVECTION_FILM: AtomicBool = AtomicBool::new(false);
/// Air faces that took a natural-convection boost (> 1x), session total.
static NATURAL_FILM_FACES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Natural-convection gain per cube-root kelvin of air-over-solid gap.
const NATURAL_FILM_K: f32 = 0.5;
/// Most the natural-convection film can raise `AIR_FILM`.
const NATURAL_FILM_CAP: f32 = 4.0;

pub fn set_natural_convection_film(on: bool) {
    NATURAL_CONVECTION_FILM.store(on, Ordering::Relaxed);
}

pub fn natural_convection_film_enabled() -> bool {
    NATURAL_CONVECTION_FILM.load(Ordering::Relaxed)
}

pub fn natural_convection_film_faces() -> u64 {
    NATURAL_FILM_FACES.load(Ordering::Relaxed)
}

/// `(1 + k * cbrt(gap)).min(cap)` for a warm-air gap in kelvin; 1x for a
/// cold, zero or non-finite gap. Pure, so it is identical at every step.
pub fn natural_convection_scale(gap_k: f32) -> f32 {
    if !gap_k.is_finite() || gap_k <= 0.0 {
        return 1.0;
    }
    (1.0 + NATURAL_FILM_K * gap_k.cbrt()).min(NATURAL_FILM_CAP)
}

/// Natural-convection multiplier for the face between `a` and `b` (`delta_k`
/// is `t_a - t_b`): warmer still air over a meltable solid with latent heat
/// (`melt_c` and `fusion_k` from the heat table) scales by the cube root of
/// the gap. Symmetric in the pair; 1x while the world system is off.
pub fn natural_convection_multiplier(a: Heat, b: Heat, delta_k: f32) -> f32 {
    if !natural_convection_film_enabled() || !delta_k.is_finite() {
        return 1.0;
    }
    let meltable = |h: Heat| !h.gas && h.melt_c.is_some() && h.fusion_k > 0.0;
    let gap = if a.air && meltable(b) {
        delta_k
    } else if b.air && meltable(a) {
        -delta_k
    } else {
        return 1.0;
    };
    let mult = natural_convection_scale(gap);
    if mult > 1.0 {
        NATURAL_FILM_FACES.fetch_add(1, Ordering::Relaxed);
    }
    mult
}

/// As `conductance_with_delta`, with an extra multiplier on the air film only.
pub fn conductance_boosted(a: Heat, b: Heat, delta_k: f32, film_boost: f32) -> f32 {
    let boost = if film_boost.is_finite() { film_boost.clamp(1.0, 3.0) } else { 1.0 };
    if boost <= 1.0 || !((a.air && !b.gas) || (b.air && !a.gas)) {
        return conductance_with_delta(a, b, delta_k);
    }
    let series = 2.0 * a.conductance * b.conductance / (a.conductance + b.conductance);
    let film = air_film(a, b, delta_k);
    (BASE * series * film * boost).min(0.16 * a.capacity.min(b.capacity))
}

/// Film multiplier for a face temperature difference: 1x when still,
/// rising 1x per 10 K, clamped to 4x. Pure function of the delta.
pub fn convection_multiplier(delta_k: f32) -> f32 {
    if !delta_k.is_finite() {
        return 1.0;
    }
    (1.0 + delta_k.abs() / 10.0).clamp(1.0, 4.0)
}

/// As `conductance`, but when convection is on an air film against a solid or
/// liquid face exchanges faster with a larger temperature difference.
pub fn conductance_with_delta(a: Heat, b: Heat, delta_k: f32) -> f32 {
    let series = 2.0 * a.conductance * b.conductance / (a.conductance + b.conductance);
    let film = if (a.air && !b.gas) || (b.air && !a.gas) {
        air_film(a, b, delta_k)
    } else {
        1.0
    };
    (BASE * series * film).min(0.16 * a.capacity.min(b.capacity))
}

/// Holds `c` at `point` while its latent store (`fuel`) fills with heat moving
/// in the direction of the change, giving heat back if it reverses. Returns
/// true when `latent_k` has gone in and the phase change completes; the cell
/// then sits at `point` with an empty store.
pub fn latent(c: &mut ThermalCell, point: f32, rising: bool, latent_k: f32) -> bool {
    let sign = if rising { 1.0 } else { -1.0 };
    let store = c.fuel + sign * (c.temperature - point);
    if store <= 0.0 {
        if c.fuel > 0.0 {
            c.fuel = 0.0;
            c.temperature = point + sign * store;
        }
        return false;
    }
    if store < latent_k {
        c.fuel = store;
        c.temperature = point;
        return false;
    }
    c.fuel = 0.0;
    c.temperature = point;
    true
}

/// Fixed-step gain into a rising phase change: at or above `point` the whole
/// gain plus any overshoot goes straight into the latent store, unclipped, so
/// small per-step increments are never lost to the temperature clamp.
pub fn latent_gain(c: &mut ThermalCell, point: f32, gain_k: f32, latent_k: f32) -> bool {
    if c.temperature >= point {
        c.fuel += gain_k + (c.temperature - point);
        c.temperature = point;
        if c.fuel >= latent_k {
            c.fuel = 0.0;
            return true;
        }
        return false;
    }
    c.temperature += gain_k;
    latent(c, point, true, latent_k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_orders_materials_like_their_physics() {
        let (water, stone, log, copper, air) =
            (of(BlockId::Water), of(BlockId::Stone), of(BlockId::Log), of(BlockId::CopperBlock), of(BlockId::Air));
        assert!(water.capacity > stone.capacity && stone.capacity > log.capacity);
        assert!(copper.conductance > stone.conductance && stone.conductance > log.conductance);
        assert!(air.gas && !water.gas);
        assert_eq!(of(BlockId::Ice).melt_c, Some(0.0));
        assert!((of(BlockId::Water).fusion_k - 79.8).abs() < 0.1);
        assert_eq!(of(BlockId::Log).ignite_c.map(f32::round), Some(260.0));
    }

    #[test]
    fn exchange_cannot_overshoot_with_six_faces() {
        for &a in ALL_BLOCK_IDS {
            for &b in ALL_BLOCK_IDS {
                let g = conductance(of(a), of(b));
                assert!(6.0 * g / of(a).capacity <= 1.0, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn latent_store_fills_then_converts_and_refunds_on_reversal() {
        let mut c = ThermalCell { temperature: 3.0, fuel: 0.0, gas: 0 };
        assert!(!latent(&mut c, 0.0, true, 10.0));
        assert_eq!((c.temperature, c.fuel), (0.0, 3.0));
        c.temperature = -5.0;
        assert!(!latent(&mut c, 0.0, true, 10.0));
        assert_eq!((c.temperature, c.fuel), (-2.0, 0.0));
        c.temperature = 12.0;
        assert!(latent(&mut c, 0.0, true, 10.0));
        assert_eq!((c.temperature, c.fuel), (0.0, 0.0));
        let mut w = ThermalCell { temperature: -4.0, fuel: 0.0, gas: 0 };
        assert!(!latent(&mut w, 0.0, false, 80.0));
        assert_eq!((w.temperature, w.fuel), (0.0, 4.0));
    }
}
