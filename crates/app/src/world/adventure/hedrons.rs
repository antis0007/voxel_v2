//! Editable mana installations: terrain owns the crystal and its support.
//! Attached socket marks show the capture state; no decorative hull survives excavation.
use super::*;
use crate::world::{BlockId, WorldType};
use engine_content::mana_sources::{Essence, TABLE};
use status::Element;
use std::cell::RefCell;
use std::sync::{LazyLock, Mutex};
mod chamber;
mod radiation;
pub(crate) mod review;
pub(crate) use chamber::{CONCRETE_SHIELD_M, Rooms};

impl From<Essence> for Element {
    fn from(value: Essence) -> Self {
        match value {
            Essence::Fire => Self::Fire,
            Essence::Frost => Self::Frost,
            Essence::Shock => Self::Shock,
            Essence::Toxic => Self::Toxic,
            Essence::Wet => Self::Wet,
        }
    }
}

const CAPTURE_COLUMN_EXTRA_BLOCKS: i32 = 9;
const DRAW_RANGE_M: f32 = 192.0;

#[derive(Clone, Copy)]
pub struct Hedron {
    /// Crystal foot and pylon reference, in voxels.
    base: IVec3,
    /// Generated ground height under it, in voxels.
    ground: i32,
    /// Edge of one hedron block, in voxels.
    block: i32,
    row: usize,
    root: bool,
}

/// The hedron in reach last tick and whether it was captured, for the notice.
static NOTICED: Mutex<Option<(u64, IVec3, bool)>> = Mutex::new(None);

fn hosts(world: &World) -> bool {
    !matches!(
        world.world_type,
        WorldType::Nether | WorldType::Manyfold | WorldType::Hall | WorldType::Realm(_) | WorldType::Superflat
    )
}

fn site(world: &World, cx: i32, cz: i32) -> Option<Hedron> {
    site_for(&world.sample_config(), cx, cz)
}

/// `--terrain-survey`: the hedrons nearest the origin as (element, x, z, ground), in metres.
pub fn survey(cfg: &engine_worldgen::WorldSampleConfig, count: usize) -> Vec<(String, f32, f32, f32)> {
    let vm = cfg.voxel_meters();
    let mut found: Vec<_> = (-6..6)
        .flat_map(|x| (-6..6).map(move |z| (x, z)))
        .filter_map(|(x, z)| site_for(cfg, x, z))
        .map(|hedron| {
            let at = hedron.centre(vm);
            (
                format!("{:?}", TABLE.essences[hedron.row].element),
                at.x,
                at.z,
                (hedron.ground + 1) as f32 * vm,
            )
        })
        .collect();
    found.sort_by(|a, b| (a.1 * a.1 + a.2 * a.2).total_cmp(&(b.1 * b.1 + b.2 * b.2)));
    found.truncate(count);
    found
}

fn site_for(cfg: &engine_worldgen::WorldSampleConfig, cx: i32, cz: i32) -> Option<Hedron> {
    engine_worldgen::hedrons::site(cfg, cx, cz).map(Hedron::from)
}
impl From<engine_worldgen::hedrons::Hedron> for Hedron {
    fn from(h: engine_worldgen::hedrons::Hedron) -> Self {
        Self {
            base: h.base,
            ground: h.ground,
            block: h.block,
            row: h.row,
            root: h.root,
        }
    }
}

impl Hedron {
    fn name(&self) -> &'static str {
        match TABLE.essences[self.row].element {
            Essence::Fire => "Fire Hedron",
            Essence::Frost => "Frost Hedron",
            Essence::Shock => "Shock Hedron",
            Essence::Toxic => "Toxic Hedron",
            Essence::Wet => "Water Hedron",
        }
    }
    fn placement(&self) -> engine_worldgen::hedrons::Hedron {
        engine_worldgen::hedrons::Hedron {
            base: self.base,
            ground: self.ground,
            block: self.block,
            row: self.row,
            root: self.root,
        }
    }
    fn centre(&self, vm: f32) -> Vec3 {
        self.placement().centre(vm)
    }
    fn pylons(&self) -> [IVec3; 4] {
        self.placement().pylons()
    }

    fn status(&self, world: &World) -> Capture {
        let cfg = world.sample_config();
        let instance = world.regions.instance_id;
        let revision = world.revision();
        let now = world.adventure.time;
        if let Some(&(old_instance, old_cfg, old_revision, status, at)) =
            CAPTURES.lock().ok().as_ref().and_then(|m| m.get(&self.base))
        {
            if instance == old_instance
                && cfg == old_cfg
                && revision == old_revision
                && (now - at).abs() < CAPTURE_REFRESH_S
            {
                return status;
            }
        }
        let core = world.get(self.placement().core(world.voxel_scale.meters())) == BlockId::Crystal;
        let socket = world.get(self.base - IVec3::Y) == BlockId::WeatheredBricks;
        let top = self.block * (TABLE.pylon_height + CAPTURE_COLUMN_EXTRA_BLOCKS);
        let block = TABLE.essences[self.row].pylon;
        let pylons = self.pylons().map(|foot| {
            let mut block_at = world.column_reader(foot.x, foot.z);
            let mut count = 0;
            let mut cap = None;
            for y in -3 * self.block..=top {
                let cell = foot + IVec3::Y * y;
                if block_at(cell.y) == block {
                    count += 1;
                    cap = Some(cell);
                }
            }
            if count >= TABLE.pylon_height { cap } else { None }
        });
        let status = Capture { core, socket, pylons };
        if let Ok(mut m) = CAPTURES.lock() {
            if m.len() >= 256 {
                m.clear();
            }
            m.insert(self.base, (instance, cfg, revision, status, now));
        }
        status
    }
    fn captured(&self, world: &World) -> bool {
        let s = self.status(world);
        s.core && s.socket && (s.pylons.into_iter().all(|p| p.is_some()) || *REVIEW_CAPTURED)
    }
}

const CAPTURE_REFRESH_S: f32 = 0.5;
#[derive(Clone, Copy)]
struct Capture {
    core: bool,
    socket: bool,
    pylons: [Option<IVec3>; 4],
}
type CaptureEntry = (u64, engine_worldgen::WorldSampleConfig, u64, Capture, f32);
static CAPTURES: LazyLock<Mutex<HashMap<IVec3, CaptureEntry>>> = LazyLock::new(Default::default);
// Review real voxel installations; never conjure an uneditable display body.
static REVIEW_CAPTURED: LazyLock<bool> =
    LazyLock::new(|| std::env::var("VOXEL_REVIEW_HEDRON").is_ok_and(|mode| mode == "captured"));

fn near(world: &World, at: Vec3, range: f32) -> Vec<Hedron> {
    if !hosts(world) {
        return Vec::new();
    }
    // Above the surface load stop no ground is resident, so no seat can be in
    // range. Skip before `site` samples terrain height for every region the
    // camera crosses: in a climb or orbit that ran planet terrain solves on
    // the main thread each frame (2 s frames on the ascent).
    let planet = crate::altitude::planet_world(world);
    if crate::altitude::altitude_m(at.as_dvec3(), planet) > crate::altitude::LOAD_STOP_M + f64::from(range) {
        return Vec::new();
    }
    let cell = engine_worldgen::sites::site_region_span(&world.sample_config());
    // Site regions are centred on index * span; seats sit within 32 m of the centre.
    let reach = range + 32.0;
    let (x0, x1) = (
        ((at.x - reach) / cell).round() as i32,
        ((at.x + reach) / cell).round() as i32,
    );
    let (z0, z1) = (
        ((at.z - reach) / cell).round() as i32,
        ((at.z + reach) / cell).round() as i32,
    );
    let vm = world.voxel_scale.meters();
    (x0..=x1)
        .flat_map(|x| (z0..=z1).map(move |z| (x, z)))
        .filter_map(|(x, z)| site(world, x, z))
        .filter(|hedron| hedron.centre(vm).distance(at) <= range)
        .collect()
}

/// Direct magical draw uses the share left by the electrical taps. A matched
/// circle gets more work from its share, without increasing the source budget.
pub fn supply(world: &World, at: Vec3, element: Option<Element>) -> f32 {
    shared_supply(world, at, element, None)
}

pub(super) fn shared_supply(world: &World, at: Vec3, element: Option<Element>, other: Option<Vec3>) -> f32 {
    let vm = world.voxel_scale.meters();
    near(world, at, TABLE.reach_m)
        .iter()
        .filter(|hedron| hedron.captured(world))
        .map(|hedron| {
            let centre = hedron.centre(vm);
            if chamber::transmission(world, centre, at) == 0.0 {
                return 0.0;
            }
            let row = &TABLE.essences[hedron.row];
            let electrical = tap_load(world, *hedron) as f32 / TAP_RATING as f32;
            let shared = other.is_some_and(|p| {
                p.distance_squared(centre) <= TABLE.reach_m.powi(2)
                    && chamber::transmission(world, centre, p) > 0.0
            });
            let users = if shared { 2.0 } else { 1.0 };
            #[cfg(feature = "multiplayer")]
            let users = users * world.multiplayer.as_ref().map_or(1.0, |context| {
                // Each remote caster can potentially draw through a tethered
                // circle before its next personal step, so reserve one share.
                let reach = TABLE.reach_m + super::circles::TETHER;
                (1 + context.opponents().filter(|p| {
                    p.feet.distance_squared(centre) <= reach.powi(2)
                }).count()) as f32
            });
            let efficiency = if element == Some(Element::from(row.element)) { TABLE.matched } else { 1.0 };
            row.mana_per_second * (1.0 - electrical).max(0.0) * efficiency / users
        })
        .sum()
}

/// One hedron as the dev panel reports it.
pub struct Report {
    pub element: String,
    pub centre_m: [f32; 3],
    pub distance_m: f32,
    pub captured: bool,
    pub pylon_block: String,
    /// Every voxel cell of the four pylons, lowest first.
    pub pylon_cells: Vec<[i32; 3]>,
    pub mana_per_second: f32,
}

/// Hedrons within `range` metres of `at`, nearest first.
pub fn report(world: &World, at: Vec3, range: f32) -> Vec<Report> {
    let vm = world.voxel_scale.meters();
    let mut found: Vec<_> = near(world, at, range)
        .into_iter()
        .map(|hedron| {
            let row = &TABLE.essences[hedron.row];
            let centre = hedron.centre(vm);
            Report {
                element: format!("{:?}", row.element),
                centre_m: centre.to_array(),
                distance_m: centre.distance(at),
                captured: hedron.captured(world),
                pylon_block: format!("{:?}", row.pylon),
                pylon_cells: hedron
                    .pylons()
                    .iter()
                    .flat_map(|foot| (1..=TABLE.pylon_height).map(move |y| (*foot + IVec3::Y * y).to_array()))
                    .collect(),
                mana_per_second: row.mana_per_second,
            }
        })
        .collect();
    found.sort_by(|a, b| a.distance_m.total_cmp(&b.distance_m));
    found
}

pub(crate) const TAP_MODE: u32 = 6;
pub(crate) const TAP_RATING: u32 = 6;
const MAX_TAP_LINKS: usize = 1024;
pub(crate) const POISONING_THRESHOLD: f32 = 0.25;

impl Capture {
    fn strained(self, load: u32) -> bool {
        let capacity = self.tap_capacity();
        (1..TAP_RATING).contains(&capacity) && load >= capacity
    }

    fn tap_capacity(self) -> u32 {
        if !self.core || !self.socket {
            0
        } else if *REVIEW_CAPTURED {
            TAP_RATING
        } else {
            (self.pylons.iter().flatten().count() as u32 * TAP_RATING) / 4
        }
    }
}

type TapLink = Result<(Hedron, u32), &'static str>;
#[derive(Default)]
struct LinkCache {
    version: Option<(u64, engine_worldgen::WorldSampleConfig, u64)>,
    links: HashMap<IVec3, TapLink>,
}

thread_local! { static LINKS: RefCell<LinkCache> = RefCell::new(LinkCache::default()); }

fn tap_link(world: &World, p: IVec3, size: i32) -> TapLink {
    let version = (world.regions.instance_id, world.sample_config(), world.revision());
    LINKS.with_borrow_mut(|cache| {
        if cache.version != Some(version)
            || (cache.links.len() >= MAX_TAP_LINKS && !cache.links.contains_key(&p))
        {
            cache.links.clear();
            cache.version = Some(version);
        }
        *cache.links.entry(p).or_insert_with(|| find_tap_source(world, p, size))
    })
}

pub(crate) fn advance_containment(world: &mut World) {
    if let Some(cell) = chamber::advance(world)
        && world.adventure.sounds.len() < 64
    {
        let at = (cell.as_vec3() + Vec3::splat(0.5)) * world.voxel_scale.meters();
        world.adventure.sounds.push(crate::audio::Event {
            cue: crate::audio::Cue::Warning,
            pos: Some(at),
            gain: 0.78,
            pitch: 0.88,
        });
    }
}

pub(crate) fn tap_source(world: &World, p: IVec3, size: i32) -> Result<(IVec3, u32), &'static str> {
    let (hedron, capacity) = tap_link(world, p, size)?;
    let core = hedron.placement().core(world.voxel_scale.meters());
    chamber::request(world, core);
    if let Some(fault) = chamber::status(world, core).extraction_fault() {
        return Err(fault);
    }
    Ok((hedron.base, capacity))
}

fn find_tap_source(world: &World, p: IVec3, size: i32) -> TapLink {
    let vm = world.voxel_scale.meters();
    let start = p.as_vec3() + Vec3::splat(size as f32 * 0.5);
    let mut status = "No Hedron in Range";
    let mut nearest = None;
    for h in near(world, start * vm, TABLE.tap_m) {
        let capture = h.status(world);
        if !capture.core {
            status = "Core Missing";
            continue;
        }
        if !capture.socket {
            status = "Socket Missing";
            continue;
        }
        let capacity = capture.tap_capacity();
        if capacity == 0 {
            status = "Stabilizer Missing";
            continue;
        }
        let target = h.centre(vm) / vm;
        let ray = target - start;
        let clear = crate::world::raycast_loaded_block_precise(
            world, start.as_dvec3(), ray, ray.length() + 0.01, |cell| {
                let local = cell - p;
                Some(if local.min_element() >= 0 && local.max_element() < size {
                    BlockId::Air
                } else {
                    let block = world.get(cell);
                    // Partial collision shapes can still seal the coupling path.
                    if chamber::shields(block) { BlockId::SteelPlate } else { block }
                })
            },
        )
        .is_some_and(|(cell, _)| {
            world.get(cell) == BlockId::Crystal && h.placement().material(cell, vm) == Some(BlockId::Crystal)
        });
        if !clear {
            status = "Coupling Path Blocked";
            continue;
        }
        let distance = ray.length_squared();
        if nearest.is_none_or(|(_, _, best)| distance < best) {
            nearest = Some((h, capacity, distance));
        }
    }
    nearest.map(|(hedron, capacity, _)| (hedron, capacity)).ok_or(status)
}

pub(crate) struct TapActivity {
    pub source: IVec3,
    pub collector: IVec3,
}

/// Reuse the last tick's storage. The source assignment is published only
/// after the factory has committed its generator and buffer state.
pub(crate) fn take_tap_activity(world: &World) -> Vec<TapActivity> {
    let mut activity = world.hedron_rooms.borrow_mut().tap_activity.take().unwrap_or_default();
    activity.clear();
    activity
}

pub(crate) fn publish_tap_activity(world: &World, mut activity: Vec<TapActivity>) {
    activity.retain(|tap| committed_flow(world, tap.collector) > 0);
    activity.sort_unstable_by_key(|tap| (tap.source.to_array(), tap.collector.to_array()));
    world.hedron_rooms.borrow_mut().tap_activity = Some(activity);
}

fn committed_flow(world: &World, p: IVec3) -> u32 {
    world.factory.nodes.get(&p)
        .filter(|node| node.kind == crate::world::factory::Kind::Generator && node.mode == TAP_MODE && node.enabled)
        .map_or(0, |node| node.flow.max(0) as u32)
}

fn active_taps(world: &World, h: Hedron) -> impl Iterator<Item = (Vec3, u32)> + '_ {
    use crate::world::factory::{self, Kind};
    let vm = world.voxel_scale.meters();
    let size = factory::step(world);
    let centre = h.centre(vm);
    let rooms = world.hedron_rooms.borrow();
    let replica = rooms.tap_activity.is_none();
    let mut index = rooms.tap_activity.as_ref().map_or(0, |taps| {
        taps.partition_point(|tap| tap.source.to_array() < h.base.to_array())
    });
    let host_taps = std::iter::from_fn(move || {
        let tap = rooms.tap_activity.as_ref()?.get(index)?;
        if tap.source != h.base {
            return None;
        }
        index += 1;
        Some(tap.collector)
    });
    // Guests receive measured node flow in the existing factory snapshot.
    let replica_taps = world.factory.nodes.iter().filter_map(move |(&p, node)| {
        (node.kind == Kind::Generator && node.mode == TAP_MODE && node.enabled && node.flow > 0
            && (p.as_vec3() * vm + Vec3::splat(0.5)).distance_squared(centre) <= TABLE.tap_m.powi(2)
            && tap_link(world, p, size).is_ok_and(|(source, _)| source.base == h.base))
            .then_some(p)
    });
    host_taps.chain(replica.then_some(replica_taps).into_iter().flatten()).filter_map(move |p| {
        let flow = committed_flow(world, p);
        (flow > 0).then(|| ((p.as_vec3() + Vec3::splat(size as f32 * 0.5)) * vm, flow))
    })
}

fn tap_load(world: &World, h: Hedron) -> u32 {
    active_taps(world, h).map(|(_, flow)| flow).sum::<u32>().min(TAP_RATING)
}

pub(in crate::world) fn exposure(world: &World, at: Vec3) -> f32 {
    let vm = world.voxel_scale.meters();
    near(world, at, chamber::RANGE_M).iter()
        .filter(|h| world.get(h.placement().core(vm)) == BlockId::Crystal)
        .map(|&h| {
            let strength = 1.6 + 0.9 * tap_load(world, h) as f32 / TAP_RATING as f32;
            local_exposure(world, h.centre(vm), at) * strength
        })
        .sum()
}

fn local_exposure(world: &World, centre: Vec3, at: Vec3) -> f32 {
    let falloff = (1.0 - at.distance(centre) / chamber::RANGE_M).max(0.0);
    if falloff == 0.0 {
        return 0.0;
    }
    falloff * chamber::transmission(world, centre, at)
}

fn nearest(world: &World, at: Vec3, range: f32) -> Option<Hedron> {
    let vm = world.voxel_scale.meters();
    near(world, at, range).into_iter().min_by(|a, b| {
        a.centre(vm).distance_squared(at).total_cmp(&b.centre(vm).distance_squared(at))
    })
}

/// Light from the two nearest exposed crystals, in element colour.
pub fn append_lights(world: &World, eye_m: Vec3, lights: &mut Vec<crate::render::TorchLight>) {
    let vm = world.voxel_scale.meters();
    let mut nearby = near(world, eye_m, radiation::REACH_M);
    nearby.sort_by(|a, b| a.centre(vm).distance_squared(eye_m).total_cmp(&b.centre(vm).distance_squared(eye_m)));
    for h in nearby.into_iter().take(2) {
        let Some((position, radius, strength)) = radiation::light(world, &h, &h.status(world)) else { continue };
        let fade = crate::mesh::models::range_fade(position.distance(eye_m), radiation::REACH_M);
        if lights.len() >= crate::render::MAX_TORCH_LIGHTS { lights.pop(); }
        lights.insert(0, crate::render::TorchLight {
            temperature_c: crate::fire_style::fallback_temperature(),
            position,
            radius,
            color: Element::from(TABLE.essences[h.row].element).color(),
            strength: strength * fade,
            moving: false,
            flame: false,
        });
    }
}

/// Radiation hum bed level and instability at `at`, for the soundscape.
pub fn hum(world: &World, at: Vec3) -> (f32, f32) {
    nearest(world, at, radiation::REACH_M).map_or((0.0, 0.0), |h| radiation::hum(world, &h, &h.status(world), at))
}

/// Says once when the hedron in reach is captured or its frame is broken.
pub fn notice(world: &mut World, at: Vec3) {
    if let Some(h) = nearest(world, at, radiation::REACH_M) {
        let status = h.status(world);
        radiation::listen(world, h, status, at);
    }
    let vm = world.voxel_scale.meters();
    let nearest = near(world, at, TABLE.reach_m).into_iter().min_by(|a, b| {
        a.centre(vm)
            .distance_squared(at)
            .total_cmp(&b.centre(vm).distance_squared(at))
    });
    let instance = world.regions.instance_id;
    let now = nearest.map(|hedron| (instance, hedron.base, hedron.captured(world)));
    let Ok(mut last) = NOTICED.lock() else { return };
    if let (Some((_, base, held)), Some(hedron)) = (now, nearest) {
        let core = hedron.placement().core(vm);
        if world.get(core) == BlockId::Crystal {
            chamber::request(world, core);
            let centre = hedron.centre(vm);
            if centre.distance_squared(at) <= 14.0_f32.powi(2)
                && world.adventure.sounds.len() < 64
                && matches!(chamber::status(world, core), chamber::Status::Sealed)
            {
                let load = tap_load(world, hedron) as f32 / TAP_RATING as f32;
                if chamber::source_tone(world, core, 3.0 - 2.1 * load) {
                    world.adventure.sounds.push(crate::audio::Event {
                        cue: crate::audio::Cue::Ward,
                        pos: Some(centre),
                        gain: 0.14 + 0.19 * load,
                        pitch: 0.54 + 0.25 * load,
                    });
                }
            }
        }
        let row = &TABLE.essences[hedron.row];
        match *last {
            Some((id, seen, was)) if id == instance && seen == base && was != held => {
                if held {
                    world.goals.note(crate::world::goals::Event::HedronCaptured);
                }
                world.expedition.say(if held {
                    format!("{} · Stabilized · {:.0} Mana/s", hedron.name(), row.mana_per_second)
                } else {
                    format!("{} · Stabilization Incomplete", hedron.name())
                });
            }
            _ => {}
        }
    }
    *last = now;
}

/// Inspection belongs to a real first-hit voxel. A removed cell cannot
/// select an invisible crystal proxy, and walls occlude the interaction.
fn focused(world: &World, player: &crate::player::Player) -> Option<Hedron> {
    let vm = world.voxel_scale.meters();
    let eye = player.eye(world.voxel_scale);
    let direction = player.forward_dir();
    let (mut cell, _) = crate::world::raycast_block(
        world,
        eye,
        direction,
        crate::world::interaction::REACH / vm,
    )?;
    if world.get(cell) == BlockId::WindowGlass {
        (cell, _) = crate::world::interaction::through_shield_window(world, player, 12.0)?;
        if world.get(cell) != BlockId::Crystal {
            return None;
        }
    }
    let h = engine_worldgen::hedrons::column(&world.sample_config(), cell.x, cell.z)?;
    let block = world.get(cell);
    let pylon = block == TABLE.essences[h.row].pylon
        && h.pylons().iter().any(|foot| {
            cell.x == foot.x
                && cell.z == foot.z
                && cell.y >= foot.y - 3 * h.block
                && cell.y <= foot.y + h.block * (TABLE.pylon_height + CAPTURE_COLUMN_EXTRA_BLOCKS)
        });
    (h.material(cell, vm) == Some(block) || pylon).then(|| Hedron::from(h))
}
pub fn prompt(world: &World, player: &crate::player::Player) -> Option<crate::world::interaction::Prompt> {
    let h = focused(world, player)?;
    let title = h.name();
    let s = h.status(world);
    let action = if !s.core {
        "[F] Inspect · Core Missing"
    } else if !s.socket {
        "[F] Inspect · Socket Missing"
    } else if h.captured(world) {
        "[F] Inspect · [Shift+F] Faults"
    } else {
        "[F] Inspect · Pylons Incomplete"
    };
    Some(crate::world::interaction::Prompt { title, action })
}
fn describe_breach(breach: chamber::Breach, vm: f32) -> String {
    let (label, cell) = match breach {
        chamber::Breach::Opening { cell, .. } => ("Shield Breach", cell),
        chamber::Breach::Concrete(cell) => ("Thin Shielding", cell),
    };
    let [x, y, z] = ((cell.as_vec3() + 0.5) * vm).to_array();
    format!("{label} · {x:.1}, {y:.1}, {z:.1} m")
}

pub fn inspect(world: &mut World, player: &crate::player::Player, history: bool) -> bool {
    let Some(h) = focused(world, player) else {
        return false;
    };
    let row = &TABLE.essences[h.row];
    let s = h.status(world);
    let count = s.pylons.into_iter().filter(|p| p.is_some()).count();
    let name = h.name();
    let vm = world.voxel_scale.meters();
    let core = h.placement().core(vm);
    if history {
        let faults = chamber::fault_history(world, core).into_iter().flatten()
            .map(|breach| describe_breach(breach, vm))
            .collect::<Vec<_>>();
        let detail = if faults.is_empty() { "No Faults".to_owned() } else { faults.join("\n") };
        world.expedition.say_for(format!("{name} · Fault History\n{detail}"), 8.0);
        return true;
    }
    let load = tap_load(world, h);
    let capacity = s.tap_capacity();
    let room = chamber::status(world, core);
    let boundary = if !s.core {
        "Core Missing".to_owned()
    } else {
        match room {
            chamber::Status::Sealed => "Containment Intact".to_owned(),
            chamber::Status::Open(Some(breach)) => describe_breach(breach, vm),
            _ => room.extraction_fault().unwrap_or_default().to_owned(),
        }
    };
    let pressure = exposure(world, player.eye(world.voxel_scale) * vm);
    let extraction = if load > 0 { "Extracting" } else { "Extraction Idle" };
    let strain = if s.strained(load) {
        " · Stabilizers at Limit"
    } else {
        ""
    };
    world.expedition.say_for(
        format!(
            "{name} · {boundary} · {extraction} {load}/{capacity} kW{strain} · Exposure {pressure:.2} · Pylons {count}/4 · {} × {}",
            row.pylon.display_name(),
            TABLE.pylon_height,
        ),
        8.0,
    );
    true
}

pub fn draw(mesh: &mut Model, world: &World, viewer: Vec3) {
    let vm = world.voxel_scale.meters();
    for h in near(world, viewer, DRAW_RANGE_M) {
        let coverage = crate::mesh::models::range_fade(h.centre(vm).distance(viewer), DRAW_RANGE_M);
        if coverage <= 0.0 {
            continue;
        }
        let mark = mesh.mark();
        let tint = Element::from(TABLE.essences[h.row].element).color();
        let s = h.status(world);
        let axis = (h.base.as_vec3() + Vec3::new(h.block as f32 * 0.5, 0.0, h.block as f32 * 0.5)) * vm;
        // Separate socket brackets disappear with their masonry supports.
        for d in [Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::NEG_Z] {
            let at = axis + d * (0.42 * vm.max(0.5));
            let support = ((at - Vec3::Y * 0.02) / vm).floor().as_ivec3();
            if world.get(support) != BlockId::WeatheredBricks {
                continue;
            }
            let size = if d.x != 0.0 {
                Vec3::new(0.20, 0.22, 0.38)
            } else {
                Vec3::new(0.38, 0.22, 0.20)
            };
            mesh.cuboid(
                at + Vec3::Y * 0.08,
                size * vm.max(0.5),
                Quat::IDENTITY,
                [0.44, 0.40, 0.32],
                0.0,
            );
        }
        for (i, foot) in h.pylons().into_iter().enumerate() {
            // Completed pylons carry the indicator on their actual top cell;
            // the empty socket mark remains visible until one is completed.
            let cap = s.pylons[i].unwrap_or(foot);
            let support = if s.pylons[i].is_some() {
                TABLE.essences[h.row].pylon
            } else {
                BlockId::WeatheredBricks
            };
            if world.get(cap) != support {
                continue;
            }
            let at = (cap.as_vec3() + Vec3::new(0.5, 1.015, 0.5)) * vm;
            let ready = s.pylons[i].is_some() && s.core && s.socket;
            mesh.cuboid(
                at,
                Vec3::new(0.50, 0.03, 0.50) * vm,
                Quat::IDENTITY,
                tint.map(|c| c * if ready { 1.0 } else { 0.50 }),
                if ready { 0.28 } else { 0.0 },
            );
        }
        if s.core && h.centre(vm).distance_squared(viewer) < 18.0_f32.powi(2) {
            draw_field(mesh, world, h, s, tint);
        }
        radiation::draw(mesh, world, h, s, tint, viewer);
        mesh.fade_since(mark, coverage);
    }
}

fn draw_field(mesh: &mut Model, world: &World, h: Hedron, capture: Capture, tint: [f32; 3]) {
    let vm = world.voxel_scale.meters();
    let centre = h.centre(vm);
    let room = chamber::status(world, h.placement().core(vm));
    let sealed = matches!(room, chamber::Status::Sealed);
    let time = world.adventure.time;
    if let chamber::Status::Open(Some(breach)) = room {
        let (cell, outward) = match breach {
            chamber::Breach::Opening { cell, direction } => (cell, direction),
            chamber::Breach::Concrete(cell) => {
                let offset = (cell.as_vec3() + 0.5) * vm - centre;
                let abs = offset.abs();
                let axis = if abs.x >= abs.y && abs.x >= abs.z { IVec3::X }
                    else if abs.y >= abs.z { IVec3::Y } else { IVec3::Z };
                (cell, if offset.dot(axis.as_vec3()) < 0.0 { -axis } else { axis })
            }
        };
        let opening = (cell.as_vec3() + 0.5) * vm;
        let side = if outward.y == 0 { Vec3::Y } else { Vec3::X };
        let direction = outward.as_vec3();
        let lip = if matches!(breach, chamber::Breach::Concrete(_)) {
            opening + direction * (vm * 0.505)
        } else { opening };
        for i in 0..5 {
            let phase = (time * 0.48 + i as f32 / 5.0).fract();
            let p = lip + direction * (phase * 1.8)
                + side * ((time * 3.0 + i as f32 * 2.4).sin() * phase * vm * 0.45);
            if chamber::transmission(world, lip, p) > 0.04 && !world.get((p / vm).floor().as_ivec3()).is_solid() {
                mesh.orb(p, 0.022 * (1.0 - phase * 0.6), tint, 0.65);
            }
        }
    } else if matches!(room, chamber::Status::Open(_)) {
        for i in 0..7 {
            let phase = (time * 0.10 + i as f32 / 7.0).fract();
            let angle = i as f32 * 2.399_963 + time * 0.17;
            let p = centre + Vec3::new(angle.cos(), 0.15 + i as f32 * 0.06, angle.sin())
                * (engine_worldgen::hedrons::Hedron::radius(vm) + 0.3 + phase * 3.0);
            if local_exposure(world, centre, p) > 0.09 && !world.get((p / vm).floor().as_ivec3()).is_solid() {
                mesh.orb(p, 0.016, tint, (1.0 - phase) * 0.45);
            }
        }
    }
    let mut load = 0;
    let mut strongest = None;
    for (coupler, flow) in active_taps(world, h) {
        load += flow;
        let direction = (coupler - centre).normalize_or_zero();
        let entry = centre + direction * (engine_worldgen::hedrons::Hedron::radius(vm) * 0.68);
        let receiver_face = 0.5 / direction.abs().max_element().max(0.001);
        let end = coupler - direction * (receiver_face + 0.012);
        let pulse = (time * 1.25).fract();
        let power = flow as f32 / TAP_RATING as f32;
        mesh.beam(entry, end, 0.008, tint, 0.12 + 0.38 * power);
        mesh.orb(entry.lerp(end, pulse), 0.031, tint, 0.8);
        mesh.orb(end, 0.033 + power * 0.027, tint, 0.65 + power * 0.7);
        if strongest.is_none_or(|(_, _, previous)| flow > previous) {
            strongest = Some((entry, end, flow));
        }
    }
    if capture.strained(load) && let Some((entry, end, _)) = strongest {
        let offset = 0.13 + (time * 5.3).sin() * 0.035;
        let cut = entry.lerp(end, 0.15) + Vec3::Y * offset;
        mesh.beam(cut - Vec3::Y * 0.07, cut + Vec3::Y * 0.07, 0.023, [0.06, 0.03, 0.09], 0.0);
    }
    if sealed && load == 0 {
        for (i, cell) in capture.pylons.iter().enumerate() {
            let Some(cell) = cell.as_ref() else { continue };
            let cap = (cell.as_vec3() + Vec3::new(0.5, 1.09, 0.5)) * vm;
            let phase = (time * 0.23 + i as f32 * 0.2).fract();
            let p = centre.lerp(cap, 0.65 + phase * 0.35);
            if local_exposure(world, centre, p) > 0.0 && !world.get((p / vm).floor().as_ivec3()).is_solid() {
                mesh.orb(p, 0.014, tint, 0.33);
            }
        }
    }
}

pub(crate) fn voxel_tint(cfg: &engine_worldgen::WorldSampleConfig, p: IVec3) -> Option<[f32; 3]> {
    let h = engine_worldgen::hedrons::column(cfg, p.x, p.z)?;
    (h.material(p, cfg.voxel_meters()) == Some(BlockId::Crystal))
        .then(|| Element::from(TABLE.essences[h.row].element).color())
}

/// Parse and check the table now; called once at startup.
pub fn validate() {
    LazyLock::force(&TABLE);
}
