//! Persistent industrial air, deposition and containment accounting.
use super::{BlockId as B, DayNightCycle, World};
use glam::IVec3;
use std::collections::BTreeMap;
mod air;
pub mod config;
pub(crate) mod geometry;
mod persistence;
pub mod presentation;
pub mod radiation;
pub mod review;
pub mod water;

pub const SPECIES: usize = 6;
pub const FUEL: usize = 3;
pub const STEAM: usize = 4;
pub const OXYGEN: usize = 5;
pub const MAX_CELLS: usize = 8192;
pub const MAX_DEPOSITS: usize = 8192;
pub type Mass = [u64; SPECIES];
/// Native voxel origin and span in native voxels (one or one metre).
pub type Key = (i32, i32, i32, i32);
pub fn pos(k: Key) -> IVec3 {
    IVec3::new(k.0, k.1, k.2)
}
pub fn total(m: &Mass) -> u64 {
    m.iter().sum()
}

#[derive(Default)]
pub struct State {
    pub air: BTreeMap<Key, Mass>,
    pub deposits: BTreeMap<(i32, i32, i32), Mass>,
    pub tick: u64,
    pub target: u64,
    pub transformed: Mass,
    pub packed: Mass,
    pub imported: Mass,
    pub withdrawn: Mass,
    pub blocked: u64,
    pub wind: [f32; 2],
    /// Regional aura levels keyed by region coordinate; not saved yet.
    pub aura: BTreeMap<(i32, i32), engine_content::aura::Region>,
    /// Banked essence per owner; not saved yet.
    pub soul: super::factory::industry::SoulNetwork,
    /// Decaying waste lots (system `radiation_decay`); kept in radiation_lots.ron.
    pub radiation: engine_sim::radiation::RadiationField,
    /// Dose at the player from the last emission pass; recomputed, never saved.
    pub dose: u32,
    /// Decay heat of all lots (milliwatts) from the last heat pass; never saved.
    pub heat_mw: u32,
    /// Sub-unit decay heat banked per machine position; never saved.
    pub heat_carry: BTreeMap<[i32; 3], u64>,
    /// Per-chunk exposure from waste lots (owner X03); kept in radiation_lots.ron.
    pub nuclear: super::factory::nuclear::NuclearLedger,
    pub(crate) topology: BTreeMap<(i32, i32, i32), bool>,
    pub(crate) faces: BTreeMap<(Key, usize), Vec<(Key, f32)>>,
    pub(crate) ground: BTreeMap<Key, Option<IVec3>>,
    condensate_cursor: Option<Key>,
}

impl State {
    /// Draw aura from the region holding `chunk`; untouched regions start full.
    /// Refused when the sparse map is at its region cap.
    pub fn draw_aura(&mut self, chunk: (i32, i32), want: u32) -> u32 {
        let dials = &engine_content::aura::DIALS;
        let key = engine_content::aura::region_of(chunk);
        if !self.aura.contains_key(&key) && self.aura.len() >= dials.max_regions {
            return 0;
        }
        self.aura.entry(key).or_insert_with(|| engine_content::aura::Region::full(dials.base_cap)).draw(want)
    }
    pub fn concentration(&self, p: IVec3, scale: f32) -> [f32; SPECIES] {
        let metre = (1.0 / scale).round() as i32;
        let o = p.div_euclid(IVec3::splat(metre)) * metre;
        let key = if self.air.contains_key(&(p.x, p.y, p.z, 1)) {
            (p.x, p.y, p.z, 1)
        } else {
            (o.x, o.y, o.z, metre)
        };
        let volume = (key.3 as f32 * scale).powi(3);
        self.air
            .get(&key)
            .map_or([0.0; SPECIES], |m| m.map(|v| v as f32 / volume))
    }
    pub fn contamination(&self, p: IVec3, scale: f32) -> u64 {
        let size = (1.0 / scale).round() as i32;
        let o = p.div_euclid(IVec3::splat(size)) * size;
        self.deposits.get(&(o.x, o.y, o.z)).map_or(0, total)
    }
}

pub fn tick(
    world: &mut World,
    player: &crate::player::Player,
    day: &DayNightCycle,
    budget: engine_core::Budget,
    blocks: &mut std::collections::HashSet<IVec3>,
    chunks: &mut std::collections::HashSet<IVec3>,
) {
    let mut state = std::mem::take(&mut world.industry);
    state.target = state.target.saturating_add(1);
    if world.rules.systems.enabled("magic") {
        let t = state.target;
        state.aura.values_mut().for_each(|r| r.tick(t));
        // Fully regenerated regions are implicitly full again; keep the map sparse.
        state.aura.retain(|_, r| r.level < r.base);
    }
    let size = super::factory::step(world);
    if world.rules.systems.enabled("magic")
        && state.target % engine_content::aura::DIALS.regen_interval_ticks == 0
    {
        // Each infusing ritual node draws one aura unit per interval from its region.
        let cs = engine_core::coords::CHUNK_SIZE;
        for (p, n) in world.factory.nodes.iter_mut() {
            if n.status == "Infusing" && state.draw_aura((p.x.div_euclid(cs), p.z.div_euclid(cs)), 1) == 0 {
                // Depleted region: the node stalls until aura regrows.
                n.status = "Aura depleted".into();
            }
        }
    }
    tick_machines(world);
    crate::mesh::water_motion::set_drop_foam(world.rules.systems.enabled("water_drop_foam"));
    if world.rules.systems.enabled("radiation_decay") {
        radiation::tick(&mut state.radiation);
        if let Some(dose) = radiation::expose(world, &state.radiation, player) {
            state.dose = dose;
        }
        if let Some(mw) = radiation::warm(world, &state.radiation, &mut state.heat_carry) {
            state.heat_mw = mw;
        }
        radiation::emit(&mut world.planes, &state.radiation);
        radiation::emit_spread(world, &state.radiation);
        radiation::ledger_step(&mut state.nuclear, &state.radiation);
        radiation::ledger_harm(world, &state.nuclear, player);
        radiation::beam_step(world, &mut state.nuclear, state.radiation.tick);
    } else {
        state.nuclear.beams.clear();
        state.dose = 0;
        state.heat_mw = 0;
        state.nuclear.exposure.clear();
    }
    geometry::invalidate(&mut state, &world.changed_cells, size);
    if state.topology.len() > MAX_CELLS * 8 {
        state.topology.clear();
        state.faces.clear();
    }
    if state.faces.len() > MAX_CELLS * 6 {
        state.faces.clear();
    }
    if state.ground.len() > MAX_CELLS * 2 {
        state.ground.clear();
    }
    if state.target.saturating_sub(state.tick) >= 4 && budget.has_time() {
        // Sampled at the world origin: the air grid is shared by every peer.
        let wind = super::wind_at(day, Some(world.sample_config()), glam::DVec2::ZERO).clamp_length_max(2.0);
        state.wind = wind.to_array();
        super::factory::industry::route(world, &mut state);
        air::step(world, &mut state, day, 1.0 / 30.0);
        water::condense(world, &mut state, budget, blocks, chunks);
        state.tick = state.tick.saturating_add(4);
        presentation::exposure(world, &state, 4.0 / 120.0);
    }
    world.industry = state;
    review::observe(world);
}

/// Block reads for installed script programs, relative to each program's origin.
struct ScriptView<'a> {
    world: &'a World,
    origin: IVec3,
    reach: i32,
}

impl ScriptView<'_> {
    fn cell(&self, dx: i32, dy: i32) -> Option<IVec3> {
        (dx.abs() <= self.reach && dy.abs() <= self.reach).then(|| self.origin + IVec3::new(dx, dy, 0))
    }
}

impl super::factory::script::Snapshot for ScriptView<'_> {
    fn query(&self, id: u8, a: [i32; 2]) -> i32 {
        match (id, self.cell(a[0], a[1])) {
            (0, Some(p)) => self.world.get(p).as_u32() as i32,
            _ => 0,
        }
    }
}

/// One fixed step of every installed script program (world rule
/// `script_computer`). Every program reads the world as it stood at the start
/// of the step; block requests apply afterwards in install order, and only
/// with creative tools. A faulted program stays stopped.
fn tick_scripts(world: &mut World) {
    use super::factory::script;
    if world.factory.scripts.is_empty() {
        return;
    }
    if !world.rules.systems.enabled("script_computer") {
        world.factory.scripts.clear();
        return;
    }
    let Some(limits) = script::limits() else {
        return;
    };
    let period = limits.install_period_steps.max(1);
    let mut running = std::mem::take(&mut world.factory.scripts);
    let (mut edits, mut requests) = (Vec::new(), Vec::new());
    for s in &mut running {
        s.wait = s.wait.saturating_add(1);
        if s.wait < period || s.vm.fault.is_some() {
            continue;
        }
        s.wait = 0;
        requests.clear();
        let view = ScriptView { world, origin: IVec3::from_array(s.origin), reach: limits.reach_cells };
        script::tick(&mut s.vm, &s.program, &view, &mut requests);
        if s.vm.fault.is_some() {
            continue;
        }
        s.ticks = s.ticks.saturating_add(1);
        for r in requests.iter().filter(|r| r.kind == 0 && r.a[2] >= 0) {
            if let Some(p) = view.cell(r.a[0], r.a[1]) {
                edits.push((p, B::from_u32(r.a[2] as u32)));
                s.requests = s.requests.saturating_add(1);
            }
        }
    }
    world.factory.scripts = running;
    if !edits.is_empty() && world.rules.mode.creative_tools() {
        world.set_many(&edits);
    }
}

/// One fixed step of the tank-hosted machines (chemical tanks, pressure chambers,
/// presses, isotope tanks, crucibles, habitat vents, essence reservoirs). Shared by
/// the game tick and the factory lab so headless scenarios run the same work.
/// Ambient the analyzer at `c` samples; `local` reads block light and cell temperature there.
pub fn analyzer_ambient(world: &World, c: IVec3, local: bool) -> engine_content::genetics::Ambient {
    let mut amb = super::factory::industry::fixed_ambient();
    if local {
        if let Some(ch) = world.chunks.get(&super::chunk_coord_from_world_block(c)) {
            let l = ch.light.get(super::ChunkData::local_index(c.x, c.y, c.z)) & 0x0F;
            amb.light = l as _;
        }
        let t = world.sandbox.cells.get(&(c.x, c.y, c.z)).map_or(crate::fire_style::fallback_temperature(), |s| s.temperature);
        amb.temp_c = t.round().clamp(-100.0, 1000.0) as _;
    }
    amb
}

pub fn tick_machines(world: &mut World) {
    tick_scripts(world);
    if !world.rules.systems.enabled("automation") {
        return;
    }
    // One census of the tank machines serves every pass below instead of a full node scan each.
    world.factory.begin_tank_pass();
    super::factory::industry::dissolve(&mut world.factory);
    super::factory::industry::pressurise(&mut world.factory);
    super::factory::industry::press(&mut world.factory);
    super::factory::industry::shear_presses(world);
    super::factory::isotope::run(&mut world.factory);
    if world.rules.systems.enabled("magic") {
        super::factory::industry::crucible(&mut world.factory);
    }
    if world.rules.systems.enabled("genetics_analyzer") {
        let local = crate::dev_switches::is("VOXEL_ANALYZER_LOCAL_AMBIENT", "1");
        let samples: Vec<(IVec3, engine_content::genetics::Ambient)> = world.factory.tank_cells().iter()
            .map(|c| (*c, analyzer_ambient(world, *c, local))).collect();
        super::factory::industry::analyze(&mut world.factory, |c| {
            samples.iter().find(|(p, _)| *p == c).map(|(_, a)| *a)
                .unwrap_or_else(super::factory::industry::fixed_ambient)
        });
    }
    if world.rules.systems.enabled("space") {
        super::factory::industry::vent_habitats(world);
    }
    if world.rules.systems.enabled("magic") {
        let lost = super::factory::industry::hold_essence(&mut world.factory);
        world.factory.stats.leak(lost);
        // Consumer: tanks over half full bank the surplus into the shared owner-0 store.
        let net = &mut world.industry.soul;
        if net.capacity == 0 {
            net.capacity = super::factory::industry::CHEMICAL_CAPACITY * 4;
        }
        let tank_cells = world.factory.tank_cells();
        for tank_cell in tank_cells.iter() {
            let Some(n) = world.factory.nodes.get_mut(tank_cell)
                .filter(|n| super::factory::industry::essence_tank(n)) else { continue };
            let surplus = n.chemical.saturating_sub(super::factory::industry::chemical_capacity(n) / 2);
            net.deposit(0, n, surplus.min(super::factory::industry::port_flow(n)));
            // Spending: tanks under a quarter full draw back from the shared store.
            let cap = super::factory::industry::chemical_capacity(n);
            if n.chemical < cap / 4 {
                let want = (cap / 4 - n.chemical).min(super::factory::industry::port_flow(n));
                net.withdraw(0, n, want);
            }
        }
    }
    world.factory.end_tank_pass();
}

pub(crate) fn accept(
    world: &World,
    state: &mut State,
    p: IVec3,
    mass: &mut [u32; SPECIES],
) -> bool {
    let key = geometry::owner(world, state, p);
    if !geometry::open(world, p) || (!state.air.contains_key(&key) && state.air.len() >= MAX_CELLS)
    {
        state.blocked = state.blocked.saturating_add(1);
        return false;
    }
    let stock = state.air.entry(key).or_default();
    for i in 0..SPECIES {
        stock[i] += u64::from(mass[i]);
        mass[i] = 0;
    }
    true
}

pub fn dirty_soil(world: &World, p: IVec3) -> bool {
    world.industry.contamination(p, world.voxel_scale.meters()) > 1000
}

pub const CLEANROOM_GATE: bool = false;
pub const CLEANROOM_MAX_MG: u64 = 0;

/// Cleanroom predicate: dormant until enclosure detection (C14) lands.
pub fn cleanroom_ok(world: &World, p: IVec3) -> bool {
    !CLEANROOM_GATE
        || (cleanroom_roofed(world, p) && cleanroom_walled(world, p) && world.industry.contamination(p, world.voxel_scale.meters()) <= CLEANROOM_MAX_MG)
}

/// Walls: at least three of four horizontal neighbours are solid.
pub fn cleanroom_walled(world: &World, p: IVec3) -> bool {
    [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z].iter().filter(|d| world.get(p + **d).is_solid()).count() >= 3
}

/// Enclosure: a solid block within 8 cells overhead.
pub fn cleanroom_roofed(world: &World, p: IVec3) -> bool {
    (1..=8).any(|d| world.get(p + IVec3::Y * d).is_solid())
}
