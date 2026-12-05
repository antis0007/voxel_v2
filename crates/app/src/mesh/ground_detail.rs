//! Metre-scale colonies: authored Blender plants plus cheap procedural blade
//! clumps. Supporting voxels own placement; edits, chunk reloads and signed
//! boundaries keep the same rules. Generated trees steer root zones and shade.
use super::{ChunkMesh, GeneratedChunk, Vertex3};
use crate::world::BlockId as B;
use glam::{IVec3, Vec3};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
mod blades;
mod clumps;
mod detritus;
mod ecology;
mod library;
mod stone;
mod understory;
use blades::Blades;

/// Sward depth and dryness (each 0..=1) of the turf at world metres, from the
/// same column ecology that places the ground cover.
pub(super) fn sward_at(chunk: &GeneratedChunk, x_m: f32, z_m: f32, ground_y_m: f32) -> (f32, f32) {
    let column = Column::at(x_m, z_m, &chunk.trees, ground_y_m);
    (column.sward_depth(), column.dry)
}

/// Read-only near-field surface census for headless checks. Integers only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SurfaceCapture {
    pub columns: u32,
    pub unloaded: u32,
    pub top: std::collections::BTreeMap<String, u32>,
    pub riser_face: std::collections::BTreeMap<String, u32>,
    pub bedrock_beds: u32,
    pub pairs: u32,
    pub treads: u32,
    pub risers: u32,
    /// Columns whose top cell is one of the requested bedrock blocks.
    pub bedrock_columns: u32,
    /// Riser face cells (within the face cap) that are a requested bedrock block.
    pub bedrock_riser_cells: u32,
    /// Tallest height step between neighbouring columns, in cells.
    pub max_riser: u32,
    /// Riser count per height step in cells (2..=16; 16 means 16 or more).
    pub riser_hist: std::collections::BTreeMap<u32, u32>,
    /// FNV-1a over every scanned column (offset, top height, top block) in scan order,
    /// so before/after runs show any surface change as a different value.
    pub digest: u64,
    /// Distinct heights (cells relative to the feet) holding an exposed bedrock cell
    /// (column top or riser face).
    pub bedrock_levels: u32,
    /// Contiguous vertical runs of those heights: how many separate beds show.
    pub bedrock_level_runs: u32,
    /// Lowest/highest exposed bedrock height relative to the feet (0 when none).
    pub bedrock_low: i32,
    pub bedrock_high: i32,
    /// Per requested bedrock block that shows: contiguous runs of its exposed heights,
    /// so each material's separate beds are counted on their own.
    pub bedrock_runs: std::collections::BTreeMap<String, u32>,
    /// Per requested bedrock block that shows: tallest contiguous exposed run, in cells
    /// (the thickest visible bed of that material).
    pub bedrock_thickest: std::collections::BTreeMap<String, u32>,
    /// Largest value in `bedrock_thickest` (0 when no bedrock shows).
    pub bedrock_max_run: u32,
}

impl SurfaceCapture {
    pub fn riser_milli(&self) -> u32 {
        self.risers.saturating_mul(1000) / self.pairs.max(1)
    }

    pub fn json(&self) -> String {
        let map = |m: &std::collections::BTreeMap<String, u32>| {
            let body: Vec<String> = m.iter().map(|(k, v)| format!("\"{k}\":{v}")).collect();
            format!("{{{}}}", body.join(","))
        };
        let hist = {
            let body: Vec<String> = self.riser_hist.iter().map(|(k, v)| format!("\"{k}\":{v}")).collect();
            format!("{{{}}}", body.join(","))
        };
        format!(
            "{{\"columns\":{},\"unloaded\":{},\"top\":{},\"riser_face\":{},\"bedrock_beds\":{},\"pairs\":{},\"treads\":{},\"risers\":{},\"riser_milli\":{},\"bedrock_columns\":{},\"bedrock_riser_cells\":{},\"max_riser\":{},\"riser_hist\":{},\"digest\":\"{:016x}\",\"bedrock_levels\":{},\"bedrock_level_runs\":{},\"bedrock_low\":{},\"bedrock_high\":{},\"bedrock_runs\":{},\"bedrock_thickest\":{},\"bedrock_max_run\":{}}}",
            self.columns, self.unloaded, map(&self.top), map(&self.riser_face), self.bedrock_beds,
            self.pairs, self.treads, self.risers, self.riser_milli(),
            self.bedrock_columns, self.bedrock_riser_cells, self.max_riser, hist, self.digest,
            self.bedrock_levels, self.bedrock_level_runs, self.bedrock_low, self.bedrock_high,
            map(&self.bedrock_runs), map(&self.bedrock_thickest), self.bedrock_max_run
        )
    }
}

/// Scans columns within `radius_cells` of `feet` (z then x ascending), finding each
/// column's top solid cell within ±96 cells. `read` returning `None` marks the column unloaded.
pub fn surface_capture(
    read: &dyn Fn(IVec3) -> Option<B>,
    feet: IVec3,
    radius_cells: i32,
    bedrock: &[B],
    ignore: &[B],
) -> SurfaceCapture {
    const WINDOW: i32 = 96;
    const FACE_CAP: i32 = 16;
    let r = radius_cells.clamp(0, 4096);
    let mut out = SurfaceCapture::default();
    let solid = |b: B| b.is_solid() && !ignore.contains(&b);
    let top_of = |x: i32, z: i32| -> Option<(i32, B)> {
        let mut above_solid = false;
        for y in (feet.y - WINDOW..=feet.y + WINDOW).rev() {
            let b = read(IVec3::new(x, y, z))?;
            let s = solid(b);
            if s && !above_solid { return Some((y, b)); }
            above_solid = b.is_solid();
        }
        None
    };
    let mut tops: std::collections::BTreeMap<(i32, i32), i32> = std::collections::BTreeMap::new();
    let mut levels: std::collections::BTreeSet<i32> = std::collections::BTreeSet::new();
    let mut by_block: std::collections::BTreeMap<String, std::collections::BTreeSet<i32>> = std::collections::BTreeMap::new();
    let mut digest: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |bytes: &[u8]| for &byte in bytes {
        digest = (digest ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    };
    for dz in -r..=r {
        for dx in -r..=r {
            if dx * dx + dz * dz > r * r { continue; }
            let (x, z) = (feet.x + dx, feet.z + dz);
            let found = top_of(x, z);
            mix(&dx.to_le_bytes());
            mix(&dz.to_le_bytes());
            match found {
                Some((y, b)) => mix(&[&(y - feet.y).to_le_bytes()[..], format!("{b:?}").as_bytes()].concat()),
                None => mix(b"-"),
            }
            match found {
                Some((y, b)) => {
                    out.columns += 1;
                    *out.top.entry(format!("{b:?}")).or_insert(0) += 1;
                    if bedrock.contains(&b) {
                        out.bedrock_columns += 1;
                        levels.insert(y - feet.y);
                        by_block.entry(format!("{b:?}")).or_default().insert(y - feet.y);
                    }
                    tops.insert((x, z), y);
                }
                None => out.unloaded += 1,
            }
        }
    }
    out.digest = digest;
    for (&(x, z), &y) in &tops {
        for (nx, nz) in [(x + 1, z), (x, z + 1)] {
            let Some(&ny) = tops.get(&(nx, nz)) else { continue };
            out.pairs += 1;
            let delta = (y - ny).abs();
            if delta == 0 { out.treads += 1; }
            out.max_riser = out.max_riser.max(delta.unsigned_abs());
            if delta < 2 { continue; }
            out.risers += 1;
            *out.riser_hist.entry(delta.unsigned_abs().min(16)).or_insert(0) += 1;
            let (hx, hz, high, low) = if y > ny { (x, z, y, ny) } else { (nx, nz, ny, y) };
            for cy in ((low + 1)..high).rev().take(FACE_CAP as usize) {
                if let Some(b) = read(IVec3::new(hx, cy, hz)) {
                    if bedrock.contains(&b) {
                        out.bedrock_riser_cells += 1;
                        levels.insert(cy - feet.y);
                        by_block.entry(format!("{b:?}")).or_default().insert(cy - feet.y);
                    }
                    *out.riser_face.entry(format!("{b:?}")).or_insert(0) += 1;
                }
            }
        }
    }
    let mut beds: Vec<B> = Vec::new();
    for &b in bedrock { if !beds.contains(&b) { beds.push(b); } }
    out.bedrock_beds = beds.iter().filter(|b| {
        let key = format!("{b:?}");
        out.top.contains_key(&key) || out.riser_face.contains_key(&key)
    }).count() as u32;
    out.bedrock_levels = levels.len() as u32;
    let mut prev: Option<i32> = None;
    for &l in &levels {
        if prev.is_none_or(|p| l != p + 1) { out.bedrock_level_runs += 1; }
        prev = Some(l);
    }
    out.bedrock_low = levels.first().copied().unwrap_or(0);
    out.bedrock_high = levels.last().copied().unwrap_or(0);
    for (name, set) in &by_block {
        let mut runs = 0u32;
        let (mut len, mut thickest) = (0u32, 0u32);
        let mut prev: Option<i32> = None;
        for &l in set {
            if prev.is_none_or(|p| l != p + 1) { runs += 1; len = 0; }
            len += 1;
            thickest = thickest.max(len);
            prev = Some(l);
        }
        out.bedrock_runs.insert(name.clone(), runs);
        out.bedrock_thickest.insert(name.clone(), thickest);
        out.bedrock_max_run = out.bedrock_max_run.max(thickest);
    }
    out
}

use ecology::Column;
use library::Species;

/// Ground cover density. Blade clumps and small plants are most of the
/// triangles near the player (up to 22k per chunk), which bounds the terrain
/// pass on integrated GPUs: measured on an Intel UHD 770, that pass was
/// geometry-bound, not pixel-bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroundDetail {
    Full = 0,
    /// The nearest band is drawn as Full draws the next one: simpler plant
    /// meshes and a third of the tall blade forms. Nothing past it.
    Reduced = 1,
    Off = 2,
}

impl GroundDetail {
    pub const ALL: [Self; 3] = [Self::Full, Self::Reduced, Self::Off];

    pub fn from_code(code: u32) -> Self {
        match code {
            1 => Self::Reduced,
            2 => Self::Off,
            _ => Self::Full,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Full => "Full",
            Self::Reduced => "Reduced",
            Self::Off => "Off",
        }
    }
}

static LEVEL: AtomicU8 = AtomicU8::new(GroundDetail::Full as u8);
static CHANGED: AtomicBool = AtomicBool::new(false);

/// `VOXEL_GROUND_DETAIL=full|reduced|off` overrides the setting (A/B captures).
fn forced() -> Option<GroundDetail> {
    static FORCED: std::sync::OnceLock<Option<GroundDetail>> = std::sync::OnceLock::new();
    *FORCED.get_or_init(|| match std::env::var("VOXEL_GROUND_DETAIL").ok()?.to_ascii_lowercase().as_str() {
        "full" | "0" => Some(GroundDetail::Full),
        "reduced" | "1" => Some(GroundDetail::Reduced),
        "off" | "2" => Some(GroundDetail::Off),
        _ => None,
    })
}

pub fn ground_detail() -> GroundDetail {
    forced().unwrap_or_else(|| GroundDetail::from_code(u32::from(LEVEL.load(Ordering::Relaxed))))
}

/// Sets the level for chunks meshed from now on. `remesh` asks the frame loop
/// to rebuild resident terrain so the change shows at once.
pub fn set_ground_detail(level: GroundDetail, remesh: bool) {
    let old = LEVEL.swap(level as u8, Ordering::Relaxed);
    if remesh && old != level as u8 && forced().is_none() {
        CHANGED.store(true, Ordering::Relaxed);
    }
}

static NEAR_DETAIL_VERTICES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Per level (Full, Reduced, Off): ground-cover vertices and chunk meshes.
static LEVEL_VERTICES: [std::sync::atomic::AtomicU64; 3] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 3];
static LEVEL_MESHES: [std::sync::atomic::AtomicU64; 3] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 3];

/// Adds the ground-cover vertices one chunk mesh emitted (session total),
/// also split by the level the mesh was built at.
pub(crate) fn record_near_detail_vertices(level: GroundDetail, count: usize, micros: u64) {
    NEAR_DETAIL_VERTICES.fetch_add(count as u64, Ordering::Relaxed);
    let slot = (level as usize).min(2);
    LEVEL_VERTICES[slot].fetch_add(count as u64, Ordering::Relaxed);
    LEVEL_MESHES[slot].fetch_add(1, Ordering::Relaxed);
    LEVEL_MICROS[slot].fetch_add(micros, Ordering::Relaxed);
}

/// Per level: microseconds spent appending ground cover (timing only, never
/// feeds simulation or mesh output).
static LEVEL_MICROS: [std::sync::atomic::AtomicU64; 3] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 3];

/// Per level in `GroundDetail::ALL` order: ground-cover append time, microseconds.
pub fn near_detail_micros_by_level() -> [u64; 3] {
    std::array::from_fn(|i| LEVEL_MICROS[i].load(Ordering::Relaxed))
}

/// Per level in `GroundDetail::ALL` order: (vertices, chunk meshes) since start.
pub fn near_detail_by_level() -> [(u64, u64); 3] {
    std::array::from_fn(|i| (LEVEL_VERTICES[i].load(Ordering::Relaxed), LEVEL_MESHES[i].load(Ordering::Relaxed)))
}

/// Zeroes the session and per-level near-detail counters so one A/B window
/// (Full, then Off) can be read on its own. Counters only; mesh output is unchanged.
pub fn reset_near_detail_counters() {
    NEAR_DETAIL_VERTICES.store(0, Ordering::Relaxed);
    for slot in 0..3 {
        LEVEL_VERTICES[slot].store(0, Ordering::Relaxed);
        LEVEL_MESHES[slot].store(0, Ordering::Relaxed);
        LEVEL_MICROS[slot].store(0, Ordering::Relaxed);
    }
    super::turf_relief::reset_relief_vertices();
}

/// True when `VOXEL_GROUND_DETAIL` overrides the saved level.
pub fn ground_detail_forced() -> bool {
    forced().is_some()
}

/// Ground-cover vertices emitted by all chunk meshes since start.
pub fn near_detail_vertices() -> u64 {
    NEAR_DETAIL_VERTICES.load(Ordering::Relaxed)
}

static NEAR_M: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);
static VIEWER_X: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(i32::MIN);
static VIEWER_Z: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// Radius in metres that keeps ground cover; 0 = no radius limit (old rule).
pub fn set_near_ground_detail_m(m: u16) {
    NEAR_M.store(m, Ordering::Relaxed);
}
static LISTED_TORCHES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Torch meshes from cells listed by the solid pass; false = old chunk scan.
pub fn set_mesh_listed_torches(on: bool) {
    LISTED_TORCHES.store(on, Ordering::Relaxed);
}
pub fn mesh_listed_torches() -> bool {
    LISTED_TORCHES.load(Ordering::Relaxed)
}
pub fn near_ground_detail_m() -> u16 {
    NEAR_M.load(Ordering::Relaxed)
}
/// Player chunk column, read at mesh-job submit for the radius test.
pub fn set_viewer_chunk(x: i32, z: i32) {
    VIEWER_X.store(x, Ordering::Relaxed);
    VIEWER_Z.store(z, Ordering::Relaxed);
}
/// True when the radius is set and the chunk's nearest point is farther than it.
pub(super) fn beyond_near_radius(chunk: &GeneratedChunk) -> bool {
    let radius = NEAR_M.load(Ordering::Relaxed);
    let vx = VIEWER_X.load(Ordering::Relaxed);
    if radius == 0 || vx == i32::MIN {
        return false;
    }
    let vz = VIEWER_Z.load(Ordering::Relaxed);
    let gap = |a: i32, b: i32| ((a - b).abs() - 1).max(0) as f32 * 32.0 * chunk.voxel_meters;
    let (dx, dz) = (gap(chunk.chunk.x, vx), gap(chunk.chunk.z, vz));
    dx * dx + dz * dz > f32::from(radius) * f32::from(radius)
}

/// True when the viewer is known and the chunk column lies more than `chunks`
/// chunks from it on either horizontal axis (Chebyshev ring distance).
pub(super) fn beyond_chunk_ring(coord: glam::IVec3, chunks: i32) -> bool {
    let vx = VIEWER_X.load(Ordering::Relaxed);
    if vx == i32::MIN {
        return false;
    }
    let vz = VIEWER_Z.load(Ordering::Relaxed);
    let dx = coord.x.saturating_sub(vx).saturating_abs();
    let dz = coord.z.saturating_sub(vz).saturating_abs();
    dx.max(dz) > chunks
}

/// True when `range_m` > 0, the viewer is known and the chunk centre lies
/// farther than `range_m` from the viewer chunk centre (horizontal metres).
pub(super) fn beyond_centre_range(chunk: &GeneratedChunk, range_m: f32) -> bool {
    beyond_centre_range_at(chunk.chunk, chunk.voxel_meters, range_m)
}

/// `beyond_centre_range` for a chunk coordinate and voxel size alone.
pub(super) fn beyond_centre_range_at(coord: glam::IVec3, voxel_meters: f32, range_m: f32) -> bool {
    let vx = VIEWER_X.load(Ordering::Relaxed);
    if range_m.is_nan() || range_m <= 0.0 || vx == i32::MIN {
        return false;
    }
    let vz = VIEWER_Z.load(Ordering::Relaxed);
    let span = 32.0 * voxel_meters;
    let dx = (coord.x - vx) as f32 * span;
    let dz = (coord.z - vz) as f32 * span;
    dx * dx + dz * dz > range_m * range_m
}

/// Distance tier of a chunk centre from the viewer chunk centre (horizontal):
/// 0 = within 32 m (full detail), 1 = 32-64 m (thinned), 2 = beyond 64 m
/// (no detail). Unknown viewer reports 0 so nothing is dropped.
pub(super) fn distance_tier(chunk: &GeneratedChunk) -> u8 {
    if beyond_centre_range(chunk, 64.0) {
        2
    } else if beyond_centre_range(chunk, 32.0) {
        1
    } else {
        0
    }
}

/// Asks resident terrain to rebuild, as a ground-detail setting change does.
pub fn request_ground_detail_rebuild() {
    CHANGED.store(true, Ordering::Relaxed);
}

/// True once after a setting change that needs resident terrain rebuilt.
pub fn take_ground_detail_change() -> bool {
    CHANGED.swap(false, Ordering::Relaxed)
}

/// The mesh LOD a detail item is drawn at, or `None` when it is skipped.
fn detail_lod(d: &Detail, lod: u8, level: GroundDetail) -> Option<u8> {
    let near = match level {
        GroundDetail::Full => lod,
        GroundDetail::Reduced => lod.saturating_add(1),
        GroundDetail::Off => return None,
    };
    if near > 1 {
        return None;
    }
    match d.kind {
        // Thin blades shimmer past the near band: keep a third of the
        // tall forms there so the switch thins cover instead of clearing it.
        Kind::Clump(b) if near == 1 && !(b.keeps_at_lod1() && (d.hash >> 28) % 3 == 0) => None,
        _ => Some(near),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Kind {
    Plant(Species),
    Clump(Blades),
    Understory(understory::Form),
    Deadwood,
    Stone,
}

pub(super) struct Detail {
    p: Vec3,
    hash: u32,
    kind: Kind,
    color: [f32; 3],
    pigment: f32,
    growth: f32,
    /// Straw tint of a blade clump's tips.
    dry: f32,
}
impl Detail {
    fn variant(&self) -> usize {
        ((self.hash >> 9) & 1) as usize
    }
    fn size(&self) -> f32 {
        self.growth * (0.88 + ((self.hash >> 2) & 255) as f32 / 255.0 * 0.24)
    }
    fn vertices(&self) -> usize {
        match self.kind {
            Kind::Plant(s) => library::mesh(s, self.variant(), 0).vertices(),
            Kind::Clump(b) => b.vertices(),
            Kind::Understory(f) => f.vertices(),
            Kind::Deadwood => detritus::VERTICES,
            Kind::Stone => stone::VERTICES,
        }
    }
    fn indices(&self) -> usize {
        match self.kind {
            Kind::Plant(s) => library::mesh(s, self.variant(), 0).indices_for(s),
            Kind::Clump(b) => b.indices(),
            Kind::Understory(f) => f.indices(),
            Kind::Deadwood => detritus::INDICES,
            Kind::Stone => stone::INDICES,
        }
    }
}
pub(super) struct DetailPlan {
    items: Vec<Detail>,
}

fn hash(p: IVec3) -> u32 {
    let mut h = (p.x as u32).wrapping_mul(0x9e3779b9)
        ^ (p.z as u32).wrapping_mul(0x85ebca6b)
        ^ (p.y as u32).wrapping_mul(0xc2b2ae35);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb352d);
    h ^ (h >> 15)
}
fn rehash(h: u32, salt: u32) -> u32 {
    hash(IVec3::new(h as i32, salt as i32, 0x2c1b_3c6d))
}
const TUFT_KIND: f32 = crate::material::terrain_family::TUFT as f32;
const STONE_KIND: f32 = crate::material::terrain_family::PEBBLE as f32;
// Bound actual geometry, not plant count: detailed colonies cannot overwhelm
// the existing mesh admission budget. Authored plants and blade clumps have
// separate caps so cheap turf never crowds out flowers and ferns.
const MAX_INDICES: usize = 12_000 * 3;
const MAX_CLUMP_INDICES: usize = 10_000 * 3;
const MAX_UNDERSTORY_INDICES: usize = 2_400 * 3;

/// Only use the exact one-cell halo shared by neighboring mesh owners. This
/// makes cover and disturbance independent of which chunks are resident.
/// The fourth value counts sides that rise a step: terrace risers and banks.
fn habitat(chunk: &GeneratedChunk, p: IVec3) -> (f32, f32, f32, f32) {
    let mut cover: f32 = 0.0;
    let mut wet: f32 = 0.0;
    let mut disturbance: f32 = 0.0;
    let mut steps: f32 = 0.0;
    for offset in [IVec3::X, -IVec3::X, IVec3::Z, -IVec3::Z] {
        let side = chunk.get_world(p + offset);
        let above = chunk.get_world(p + offset + IVec3::Y);
        if matches!(side, B::Log | B::Leaves | B::PineLeaves | B::PalmLeaves | B::Bush)
            || matches!(above, B::Log | B::Leaves | B::PineLeaves | B::PalmLeaves | B::Bush)
        {
            cover += 0.25;
        }
        if side == B::Water || above == B::Water {
            wet += 0.35;
        }
        if matches!(
            side,
            B::Gravel | B::Cobblestone | B::Planks | B::StoneBricks
        ) || above.is_opaque()
        {
            disturbance += 0.20;
        }
        if above.is_opaque() || !side.is_opaque() {
            steps += 0.25;
        }
    }
    (cover.min(1.0), wet.min(1.0), disturbance.min(0.8), steps)
}

fn species(substrate: B, cover: f32, wet: f32, colony: f32, hash: u32) -> Species {
    if substrate == B::FungalSoil || (cover > 0.45 && hash & 3 == 0) {
        Species::Mushroom
    } else if cover > 0.20 || wet > 0.3 {
        Species::Fern
    } else if colony > 0.62 && hash & 3 == 1 {
        Species::Flower
    } else if colony < 0.37 || (colony > 0.62 && hash & 3 == 2) {
        Species::Clover
    } else {
        Species::Grass
    }
}

fn habitat_species(
    climate: engine_worldgen::landscape::Landscape,
    shade: f32,
    wet: f32,
    colony: f32,
    hash: u32,
) -> Species {
    let moisture = (climate.moisture + 0.5 * wet + 0.25 * climate.riparian).min(1.0);
    let sun = 1.0 - shade;
    let temperate = (1.0 - 3.2 * (climate.temperature - 0.52).abs()).max(0.0);
    let damp = ((moisture - 0.43) / 0.35).clamp(0.0, 1.0);
    let weights = [
        (Species::Grass, 0.15 + sun * (1.0 - 0.65 * damp)),
        (Species::Clover, sun * temperate * (1.0 - colony) * (1.0 - wet)),
        (Species::Flower, 1.8 * sun * temperate * colony.powi(2) * (1.0 - wet)),
        (Species::Fern, 2.4 * damp * shade.max(wet)),
        (Species::Mushroom, 1.3 * damp * shade.powi(2) * colony),
    ];
    let total: f32 = weights.iter().map(|&(_, weight)| weight).sum();
    let mut roll = (hash & 65535) as f32 / 65536.0 * total;
    for (species, weight) in weights {
        if roll < weight {
            return species;
        }
        roll -= weight;
    }
    Species::Grass
}

fn plant_tint(biome: engine_worldgen::landscape::Biome) -> [f32; 3] {
    use engine_worldgen::landscape::Biome::*;
    match biome {
        Marsh | Fen | CycadMarsh => [0.87, 1.04, 0.92],
        Rainforest | CloudForest | RedwoodGrove => [0.82, 1.04, 0.97],
        Taiga | Tundra | Alpine => [0.90, 0.96, 1.12],
        Savanna | Heathland | Badlands => [1.12, 0.94, 0.81],
        _ => [1.0; 3],
    }
}

fn fern_colony(p: IVec3, scale: f32, column: &Column, wet: f32, disturbance: f32, lush: bool) -> bool {
    let shade = if lush { column.rainforest.max(column.shade * 0.80) } else { column.rainforest };
    if shade < if lush { 0.34 } else { 0.25 } || column.root > 0.55 || disturbance >= 0.40 {
        return false;
    }
    let habitat = 0.55 * column.meadow + 0.30 * column.local + 0.15 * shade;
    if habitat + 0.18 * wet < 0.44 {
        return false;
    }
    // One broad fern per two-metre square. Choose the anchor in world space
    // so fine voxels and neighboring chunk owners share the spacing.
    plant_anchor(p, scale, 2.0, 166_067)
}

fn plant_anchor(p: IVec3, scale: f32, spacing: f32, salt: i32) -> bool {
    let span = (spacing / scale).round().max(1.0) as i32;
    let (x, z) = (p.x.div_euclid(span), p.z.div_euclid(span));
    let anchor = hash(IVec3::new(x, salt, z));
    // Keep centres in the middle half of each square so colonies do not
    // place two broad fronds against opposite sides of the same boundary.
    let offset_x = (128 + (anchor & 255) as i32) * span / 512;
    let offset_z = (128 + ((anchor >> 8) & 255) as i32) * span / 512;
    p.x.rem_euclid(span) == offset_x && p.z.rem_euclid(span) == offset_z
}

impl DetailPlan {
    pub fn empty_plan() -> Self {
        Self { items: Vec::new() }
    }
    pub fn new(chunk: &GeneratedChunk, cancel: &AtomicBool) -> Option<Self> {
        // `--compact-ground-detail-mesh`: reuse this worker's staging vectors
        // and hand out an exact-fit plan. Off keeps the old allocations.
        let compact = super::memory::compact_ground_detail_enabled();
        let (mut items, mut clumps, mut woods) = if compact {
            let held = PLAN_SCRATCH.with(|s| s.take());
            super::memory::note_ground_detail_plan_scratch(held.is_some());
            held.unwrap_or_default()
        } else {
            (Vec::new(), Vec::new(), Vec::new())
        };
        // Saplings and deadwood are few and large: they keep their own budget
        // so a dense sward cannot crowd them out of the hash-ordered cap.
        let scale = chunk.voxel_meters;
        let trees = if compact {
            let mut trees = take_tree_scratch();
            ecology::local_trees_into(chunk, &mut trees);
            trees
        } else {
            ecology::local_trees(chunk)
        };
        let rainforest = trees.iter().any(|tree| tree.rainforest);
        let seed = chunk.flora_config.as_ref().map_or(0, |cfg| cfg.seed);
        let lush = chunk.generator_version >= engine_voxel::CANOPY_UNDERSTORY_GENERATOR;
        let watershed = chunk.flora_config.as_ref().is_some_and(|cfg| {
            cfg.is_planet() && cfg.generator_version == engine_voxel::WATERSHED_EROSION_GENERATOR
        });
        for z in 0..32 {
            if cancel.load(Ordering::Relaxed) {
                if compact {
                    put_plan_scratch(items, clumps, woods);
                    put_tree_scratch(trees);
                }
                return None;
            }
            for x in 0..32 {
                let roof = chunk
                    .sky_ceiling
                    .get(((z + 1) * 34 + x + 1) as usize)
                    .copied();
                let max_y = roof.map_or(32, |h| (h - chunk.chunk.y * 32 + 1).clamp(0, 32));
                for y in (0..max_y).rev() {
                    let p = chunk.chunk * 32 + IVec3::new(x, y, z);
                    let b = chunk.get_world(p);
                    let cold_turf = watershed && b == B::SnowGrass;
                    let growing = matches!(b, B::Grass | B::FungalSoil);
                    let forest_moss = (rainforest || lush) && b == B::GroveMoss;
                    let wet_soil = lush && matches!(b, B::Mud | B::Sand);
                    if !growing && !forest_moss && !wet_soil && !cold_turf
                        && !matches!(b, B::Gravel | B::Stone | B::Sand | B::Dirt | B::Limestone)
                    {
                        continue;
                    }
                    // One surface per column. A cover removes this plant even
                    // when the owning surface lies on the upper chunk boundary.
                    if chunk.get_world(p + IVec3::Y) != B::Air {
                        break;
                    }
                    let h = hash(p);
                    let world = p.as_vec3() * scale;
                    let (cover, wet, disturbance, steps) = habitat(chunk, p);
                    let column = Column::at(world.x, world.z, &trees, world.y + scale);
                    let canopy = cover.max(column.shade * 0.6);
                    let fern = (b == B::Grass || forest_moss)
                        && fern_colony(p, scale, &column, wet, disturbance, lush);
                    let sedge = wet_soil && wet >= 0.35 && disturbance < 0.4
                        && column.meadow > 0.35 && plant_anchor(p, scale, 1.5, 194_071);
                    let cold_tuft = cold_turf && column.sward > 0.58 && column.bare < 0.5
                        && column.root < 0.55 && disturbance < 0.4
                        && plant_anchor(p, scale, 1.5, 86_243);
                    if b == B::Grass {
                        // Seeded soil fertility when the world sampler is here,
                        // otherwise a moisture/dryness proxy from chunk data.
                        let fertility = chunk.flora_config.as_ref().map_or_else(
                            || (0.45 + 0.35 * wet.min(1.0) - 0.30 * column.dry).clamp(0.0, 1.0),
                            |cfg| engine_worldgen::soil::fertility_at(cfg, p.x, p.z),
                        );
                        clumps::plan(chunk, &mut clumps, p, h, &column, wet, disturbance, steps, fertility);
                    }
                    if column.wood_fall > 0.16 && detritus::forest_floor(b)
                        && roof.is_none_or(|y| y <= p.y + (4.0 / scale) as i32)
                    {
                        detritus::plan(chunk, &mut clumps, p, rehash(h, seed), &column, wet, disturbance, steps);
                    }
                    if column.shade.max(column.edge) > 0.12 && detritus::forest_floor(b)
                        && roof.is_none_or(|y| y <= p.y + (4.0 / scale) as i32)
                    {
                        understory::plan(chunk, &mut woods, p, rehash(h, seed), b, &column, wet, disturbance, steps);
                    }
                    let density = if growing {
                        // A second, finer field breaks large blobs into related
                        // colonies. Quiet gaps survive between their centers.
                        (0.10 + 1.6 * column.meadow.powi(2))
                            * (0.4 + column.local)
                            * (1.0 - disturbance)
                            * (1.0 - column.bare)
                            * (1.0 - 0.7 * column.root)
                    } else if b == B::Sand {
                        0.035
                    } else {
                        0.11
                    };
                    if !fern && !sedge && !cold_tuft
                        && (forest_moss || cold_turf || b == B::Mud || (h & 65535) as f32 / 65535.0 > density * scale * scale) {
                        break;
                    }
                    let top = p.as_vec3()
                        + Vec3::new(
                            0.22 + ((h >> 16) & 255) as f32 / 455.0,
                            1.0,
                            0.22 + ((h >> 24) & 255) as f32 / 455.0,
                        );
                    if !fern && b != B::FungalSoil && chunk.sky_visibility(top, Vec3::Y) < 0.18 {
                        break;
                    }
                    let mut tint = [1.0; 3];
                    let kind = if cold_tuft {
                        Kind::Clump(blades::Blades::Bent)
                    } else if sedge {
                        Kind::Clump(blades::Blades::SeedHead)
                    } else if fern {
                        Kind::Plant(Species::Fern)
                    } else if growing && !(h >> 12).is_multiple_of(19) {
                        let plant = if b == B::FungalSoil {
                            Species::Mushroom
                        } else if let Some(cfg) = &chunk.flora_config {
                            let climate = engine_worldgen::landscape::sample(cfg, p.x, p.z);
                            if watershed {
                                tint = plant_tint(climate.biome);
                            }
                            habitat_species(climate, canopy, wet, column.colony, rehash(h, cfg.seed))
                        } else {
                            species(b, canopy, wet, column.colony, h)
                        };
                        Kind::Plant(plant)
                    } else {
                        Kind::Stone
                    };
                    let color = if matches!(kind, Kind::Plant(_)) {
                        tint
                    } else if growing {
                        [0.29, 0.27, 0.22]
                    } else {
                        b.color(p)
                    };
                    items.push(Detail {
                        p: top,
                        hash: h,
                        kind,
                        color,
                        pigment: 0.96 + ((h >> 8) & 255) as f32 / 255.0 * 0.08,
                        growth: if cold_tuft { 0.7 + column.local * 0.45 }
                            else if sedge { 1.5 + column.local * 0.6 }
                            else if fern && lush { 2.35 + column.local * 1.20 }
                            else if fern { 1.9 + column.local * 0.9 }
                            else { 1.0 },
                        dry: if cold_tuft { 0.65 + column.dry * 0.35 } else { 0.0 },
                    });
                    break;
                }
            }
        }
        cap(&mut items, MAX_INDICES);
        cap(&mut clumps, MAX_CLUMP_INDICES);
        items.append(&mut clumps);
        cap(&mut woods, MAX_UNDERSTORY_INDICES);
        items.append(&mut woods);
        let size = std::mem::size_of::<Detail>();
        if compact {
            let mut out = Vec::with_capacity(items.len());
            out.extend(items.drain(..));
            put_plan_scratch(items, clumps, woods);
            put_tree_scratch(trees);
            super::memory::note_ground_detail_plan(out.capacity() * size, out.len() * size);
            return Some(Self { items: out });
        }
        super::memory::note_ground_detail_plan(items.capacity() * size, items.len() * size);
        Some(Self { items })
    }
    pub fn empty(&self) -> bool {
        self.items.is_empty()
    }
    pub fn vertices(&self) -> usize {
        self.items.iter().map(Detail::vertices).sum()
    }
    pub fn indices(&self) -> usize {
        self.items.iter().map(Detail::indices).sum()
    }
    /// Drops the items `append` would skip at this LOD and density, so the
    /// plan's vertex and index counts budget only what is drawn.
    pub fn for_lod(mut self, lod: u8, level: GroundDetail) -> Self {
        self.items.retain(|d| detail_lod(d, lod, level).is_some());
        self.refit();
        self
    }
    /// `--compact-ground-detail-mesh`: after a retain drops items, release the
    /// spare capacity so the held plan stays exact-fit. Contents unchanged.
    fn refit(&mut self) {
        if !super::memory::compact_ground_detail_enabled() || self.items.capacity() == self.items.len() {
            return;
        }
        let size = std::mem::size_of::<Detail>();
        let before = self.items.capacity() * size;
        self.items.shrink_to_fit();
        super::memory::note_ground_detail_refit(before.saturating_sub(self.items.capacity() * size));
    }
    /// Mid-distance thinning: keeps a seeded half of plants (blades) and
    /// deadwood (detritus); stones, clumps and understory all stay. The choice
    /// depends only on each item's position hash, so rebuilds are stable.
    pub fn thinned(mut self) -> Self {
        self.items.retain(|d| match d.kind {
            Kind::Plant(_) | Kind::Deadwood => rehash(d.hash, 0x5EED_1A7E) & 1 == 0,
            Kind::Stone | Kind::Clump(_) | Kind::Understory(_) => true,
        });
        self.refit();
        self
    }
    pub fn append(&self, chunk: &GeneratedChunk, mesh: &mut ChunkMesh, lod: u8, level: GroundDetail) {
        for d in &self.items {
            let Some(near) = detail_lod(d, lod, level) else { continue };
            match d.kind {
                Kind::Plant(_) => library::append(mesh, d, chunk.voxel_meters, near),
                Kind::Clump(b) => blades::append(mesh, d, b, d.dry, chunk.voxel_meters),
                Kind::Understory(f) => understory::append(mesh, d, f, chunk.voxel_meters),
                Kind::Deadwood => detritus::append(mesh, d, chunk.voxel_meters),
                Kind::Stone => {
                    let size = (0.065 + (d.hash & 255) as f32 / 255.0 * 0.10) / chunk.voxel_meters;
                    stone::append(mesh, d, chunk.voxel_meters, size);
                }
            }
        }
    }
}

type PlanScratch = (Vec<Detail>, Vec<Detail>, Vec<Detail>);

thread_local! {
    /// Per-worker staging vectors for `--compact-ground-detail-mesh` planning.
    static PLAN_SCRATCH: std::cell::Cell<Option<PlanScratch>> = const { std::cell::Cell::new(None) };
    /// Per-worker local-tree buffer for `--compact-ground-detail-mesh`.
    static TREE_SCRATCH: std::cell::Cell<Option<Vec<crate::mesh::TreeFootprint>>> = const { std::cell::Cell::new(None) };
}

/// Take this worker's cleared tree buffer, counting reuse vs fresh.
fn take_tree_scratch() -> Vec<crate::mesh::TreeFootprint> {
    let held = TREE_SCRATCH.with(|s| s.take());
    super::memory::note_ground_detail_tree_scratch(held.is_some());
    held.unwrap_or_default()
}

/// Return the tree buffer cleared; an unusually large one is released.
fn put_tree_scratch(mut trees: Vec<crate::mesh::TreeFootprint>) {
    const KEEP: usize = 256;
    trees.clear();
    if trees.capacity() > KEEP {
        trees = Vec::new();
    }
    TREE_SCRATCH.with(|s| s.set(Some(trees)));
}

/// Return cleared staging vectors to this worker. A buffer that grew past a
/// whole chunk's columns is released so one odd chunk cannot pin memory.
fn put_plan_scratch(mut items: Vec<Detail>, mut clumps: Vec<Detail>, mut woods: Vec<Detail>) {
    const KEEP: usize = 32 * 32 * 4;
    for v in [&mut items, &mut clumps, &mut woods] {
        v.clear();
        if v.capacity() > KEEP {
            *v = Vec::new();
        }
    }
    PLAN_SCRATCH.with(|s| s.set(Some((items, clumps, woods))));
}

/// Keep a hash-ordered prefix within `limit` indices, so which items survive
/// does not depend on scan order.
fn cap(items: &mut Vec<Detail>, limit: usize) {
    items.sort_unstable_by_key(|d| d.hash);
    let mut indices = 0;
    items.retain(|d| {
        let n = d.indices();
        if indices + n > limit {
            false
        } else {
            indices += n;
            true
        }
    });
}

#[cfg(test)]
mod tests;
