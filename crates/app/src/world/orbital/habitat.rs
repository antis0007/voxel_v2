//! Editable lift habitats use ordinary chunks, cylinder motion and finite gas.
//! A habitat registered since the wing landed adds a generated station wing
//! (`engine_worldgen::station`) past the drum's far endcap.
use crate::{player::Player, world::{World, BlockId as B}};
use glam::{IVec3, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
mod geometry;
mod pressure;
mod airlock;
mod arrival;
mod boiling;
/// Read-only boiling rules and water fate for the dev engine.
pub fn boiling_snapshot(celsius: Option<f64>, pressure_pa: Option<f64>) -> serde_json::Value { boiling::snapshot(celsius, pressure_pa) }
pub mod drum;
pub mod rim;
pub mod residents;
pub mod persistence;
#[cfg(test)]
mod tests;
pub use geometry::{acceleration, allows_cell, protects, register, Bore, Grid};
pub use airlock::{interact, prompt};

/// Local metre coordinates of the cabin-side and station-side hatch panels.
pub const HATCH_X: [i32; 2] = [4, 10];
pub const THROAT_X_M: f32 = 3.0;
pub(crate) const MIN_BREATHING_PRESSURE_PA: f64 = 30_000.0;

#[derive(Deserialize)]
pub struct Config {
    radius_m: i32, length_m: i32, shell_m: i32,
    pressure_pa: f64, tank_volume_m3: f64, tank_pressure_pa: f64,
    pub minimum_breach_radius_m: f32, pub hull_cost_per_m3: f32,
    /// Bore of newly built habitats; without it they keep the drum above and a flat wing.
    #[serde(default)]
    deck: Option<Bore>,
    /// Station forms a new habitat is drawn from by weight; empty keeps `deck`.
    #[serde(default)]
    forms: Vec<Form>,
}
#[derive(Deserialize)]
pub struct Form {
    name: String,
    weight: u32,
    bore: Bore,
}
pub fn config() -> &'static Config {
    static CONFIG: std::sync::LazyLock<Config> = std::sync::LazyLock::new(|| {
        ron::from_str(include_str!("../../../../../assets/station_habitat.ron"))
            .unwrap_or(Config { radius_m: 6, length_m: 16, shell_m: 2,
                pressure_pa: 101325.0, tank_volume_m3: 12.0, tank_pressure_pa: 400000.0,
                minimum_breach_radius_m: 6.0, hull_cost_per_m3: 100.0, deck: None, forms: Vec::new() })
    });
    &CONFIG
}

#[derive(Default, Serialize, Deserialize)]
pub struct State {
    pub habitats: Vec<Habitat>,
    #[serde(default)]
    pub cargo: super::cargo::State,
    #[serde(skip)]
    pub exposure_s: f32,
    #[serde(skip)]
    steps: u32,
    #[serde(skip)]
    building: Option<(IVec3, Grid)>,
    /// Shield-door anchors the station opened for the player; closed again
    /// once they walk away. Runtime only.
    #[serde(skip)]
    pub(crate) auto_doors: Vec<IVec3>,
    /// Collision body of the crown rims in reach. Runtime only.
    #[serde(skip)]
    pub(crate) rim: rim::State,
}

#[derive(Serialize, Deserialize)]
pub struct Habitat {
    pub origin: IVec3,
    pub berth: Vec3,
    pub cell: glam::IVec2,
    pub build_cursor: usize,
    pub ready: bool,
    pub gas: Vec<[f64; 2]>,
    pub tank: [f64; 2],
    pub cabin: [f64; 2],
    pub escaped: [f64; 2],
    /// -1 idle; 0 cycling toward cabin; 1 cycling toward habitat.
    pub cycle: i8,
    pub doors_open: [bool; 2],
    /// Gas grid bounds; habitats saved before the wing keep the drum box.
    #[serde(default)]
    pub grid: Grid,
    /// Seed of the generated wing; `None` for a drum-only habitat.
    #[serde(default)]
    pub wing: Option<u32>,
    /// Planned wing inhabitants, filled once; dead ones are removed.
    #[serde(default)]
    pub residents: Vec<residents::Resident>,
    #[serde(default)]
    pub populated: bool,
    /// Wing under construction on a habitat that already held air.
    #[serde(default)]
    pub retrofit: bool,
    /// Ring-deck bore; `None` for the config drum of habitats saved before it.
    #[serde(default)]
    pub bore: Option<Bore>,
    #[serde(skip)]
    volumes: Vec<f64>,
    #[serde(skip)]
    faces: Vec<[f64; 3]>,
    #[serde(skip)]
    dirty: BTreeSet<usize>,
}

pub fn note_edit(state: &mut State, p: IVec3, scale: f32) {
    let m = ((p.as_vec3() + Vec3::splat(0.5)) * scale).floor().as_ivec3();
    for h in &mut state.habitats {
        for q in [m, m - IVec3::X, m - IVec3::Y, m - IVec3::Z] {
            if let Some(i) = h.index(q - h.origin) { h.dirty.insert(i); }
        }
    }
}

pub fn readings(world: &World, player: &Player) -> Option<(f64, f64)> {
    if let Some(r) = world.orbital.express.ride.filter(|r| !r.deck) {
        let crown = (r.berth_m + glam::DVec3::Y * r.profile.length_m).as_vec3();
        if let Some(h) = world.orbital.habitats.habitats.iter().find(|h| h.origin.as_vec3().distance(crown) < 1.0) {
            return Some((engine_sim::atmosphere::pressure(h.cabin, cabin_volume()), h.cabin[0] / cabin_volume()));
        }
    }
    readings_at(world, player.precise_eye(world.voxel_scale) * f64::from(world.voxel_scale.meters()))
}

pub(crate) fn readings_at(world: &World, position_m: glam::DVec3) -> Option<(f64, f64)> {
    let mut near_habitat = false;
    for h in &world.orbital.habitats.habitats {
        let local = (position_m - h.origin.as_dvec3()).as_vec3();
        if !h.ready || local.length() > 200.0 { continue; }
        near_habitat = true;
        let Some(i) = h.index(local.floor().as_ivec3()) else { continue; };
        let volume = h.volumes.get(i).copied().unwrap_or(1.0).max(0.001);
        let gas = h.gas.get(i).copied().unwrap_or([0.0; 2]);
        return Some((engine_sim::atmosphere::pressure(gas, volume), gas[0] / volume));
    }
    near_habitat.then_some((0.0, 0.0))
}

pub fn tick(world: &mut World, player: &Player) {
    if world.ca_view.is_some() { return; }
    arrival::step(world, player);
    let mut state = std::mem::take(&mut world.orbital.habitats);
    for h in &mut state.habitats { geometry::retrofit(world.seed, h); }
    // Before any hull block lands, so the first mesh of the drum already curves.
    drum::publish(&state.habitats);
    // Keep the bounds registered while ordinary voxel edits build the module.
    for index in 0..state.habitats.len() {
        world.orbital.habitats.building = Some((state.habitats[index].origin, state.habitats[index].grid));
        geometry::build(world, &mut state.habitats[index]);
    }
    state.steps = state.steps.wrapping_add(1);
    for h in &mut state.habitats {
        world.orbital.habitats.building = Some((h.origin, h.grid));
        if !h.ready { continue; }
        pressure::refresh(world, h);
        if state.steps.is_multiple_of(12) {
            let docked = world.orbital.express.ride.is_some_and(|r| r.ascending && r.docked()
                && (r.cabin_m().as_vec3() - h.origin.as_vec3()).length() < 1.0);
            let started = pressure::timed();
            pressure::step(h, 0.1, docked);
            pressure::report(h, state.steps, started);
            boiling::step(world, h, state.steps / 12);
            airlock::step(world, h, player);
            residents::populate(h);
            residents::advance(world, h, player);
        }
    }
    world.orbital.habitats = state;
    // One sealed-room probe per step: the exposure rule below asks three times.
    let sealed = readings(world, player);
    let open_air = || {
        if !world.rules.systems.enabled("space") { return None; }
        let c = engine_content::climate::planet("home")?;
        let h = player.precise_eye(world.voxel_scale).y * f64::from(world.voxel_scale.meters());
        let p = c.pressure_at(h.max(0.0)) * 1000.0;
        Some((p, p * c.gas_fraction("oxygen")))
    };
    // Open air colder than -40 C at height harms like thin air, unless sealed in a habitat.
    let freezing = sealed.is_none() && world.rules.systems.enabled("space")
        && engine_content::climate::planet("home").is_some_and(|c| {
            let h = player.precise_eye(world.voxel_scale).y * f64::from(world.voxel_scale.meters());
            c.temp_at(h.max(0.0)) < 233.15
        });
    if let Some((p, oxygen)) = sealed.or_else(open_air) {
        if freezing || p < MIN_BREATHING_PRESSURE_PA || oxygen < 12_000.0 {
            world.orbital.habitats.exposure_s += crate::simulation::STEP_SECONDS;
            if world.orbital.habitats.exposure_s >= 1.0 {
                world.orbital.habitats.exposure_s -= 1.0;
                let suit = !world.adventure.is_dead() && world.rules.systems.enabled("space")
                    && crate::world::factory::industry::breathe_suit_tank(&mut world.inventory);
                if !suit && !world.rules.mode.creative_tools() {
                    world.adventure.environment_damage(6.0, crate::world::adventure::death::Cause::Suffocation);
                }
            }
        } else { world.orbital.habitats.exposure_s = 0.0; }
    } else { world.orbital.habitats.exposure_s = 0.0; }
}

pub fn cabin_volume() -> f64 {
    let width = super::express::HALF_WIDTH_M as f64 * 2.0;
    width * width * super::express::HEIGHT_M as f64
}

/// Vessel state carried unchanged between the world and orbit layers.
#[derive(Clone, Debug, PartialEq)]
pub struct Vessel {
    pub mass_kg: f64,
    pub crew: Vec<u32>,
    pub joints: Vec<(u32, u32)>,
    pub owner: u32,
}

/// Launch-pad gate: must be on the pad, owned by the requester and drive-upgraded.
pub fn launch_transfer(v: &Vessel, on_pad: bool, requester: u32, drive_upgrade: u32) -> Result<Vessel, &'static str> {
    if !on_pad {
        return Err("Not on a launch pad");
    }
    if v.owner != requester {
        return Err("Not the owner");
    }
    if drive_upgrade < 1 {
        return Err("Needs drive upgrade 1");
    }
    Ok(v.clone())
}

pub fn ordinary_spell_allowed(world: &World, cell: IVec3) -> bool {
    !protects(world, cell) || world.get(cell) != B::SteelBlock
}

/// Where the player is inside a station and the way back to the lift.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wayfinding {
    pub room: &'static str,
    /// Straight-line metres to the docked lift cabin.
    pub lift_m: f32,
    /// Direction to the lift relative to the view, as one of eight arrows.
    pub lift_arrow: &'static str,
}

fn room_name(kind: engine_worldgen::station::Kind) -> &'static str {
    use engine_worldgen::station::Kind;
    match kind {
        Kind::Airlock => "Airlock",
        Kind::Corridor => "Spine corridor",
        Kind::Trade => "Trade concourse",
        Kind::Crew => "Crew room",
        Kind::Quarters => "Quarters",
        Kind::Freight => "Freight bay",
        Kind::Galley => "Galley",
        Kind::Engineering => "Engineering",
        Kind::Damaged => "Breached section",
    }
}

/// Room under the player's feet and the bearing to the lift, inside a station.
pub fn wayfinding(world: &World, player: &Player) -> Option<Wayfinding> {
    let eye = player.precise_eye(world.voxel_scale) * f64::from(world.voxel_scale.meters());
    let h = world.orbital.habitats.habitats.iter()
        .find(|h| h.ready && (eye - h.origin.as_dvec3()).length() < 200.0)?;
    let local = (eye - h.origin.as_dvec3()).as_vec3();
    let room = geometry::room_at(h, local).map(room_name).unwrap_or(if local.x < 11.0 { "Lift deck" } else { "Drum" });
    let to = -Vec3::new(local.x, 0.0, local.z);
    let lift_m = to.length();
    // Bearing relative to the view yaw; forward is (sin yaw, -cos yaw).
    let heading = to.x.atan2(-to.z) - player.yaw;
    let octant = (heading / std::f32::consts::FRAC_PI_4).round().rem_euclid(8.0) as usize;
    const ARROWS: [&str; 8] = ["↑", "↗", "→", "↘", "↓", "↙", "←", "↖"];
    Some(Wayfinding { room, lift_m, lift_arrow: ARROWS[octant] })
}
