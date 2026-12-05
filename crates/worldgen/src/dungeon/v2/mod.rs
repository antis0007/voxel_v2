//! Generator 32 complexes. A complex has a job (its stone, its rooms, its
//! hazard), a footprint of five to twelve rooms on a 30 m lattice, up to three
//! levels joined by ramps, one tall reveal hall with a balcony that links the
//! top two levels, and a sealed core reached only through a puzzle room.
//! Rooms and corridors are built from one construction kit (piers, ribs,
//! vaults, beams, lintels), so a complex reads as built rather than dug.
//!
//! Planning runs once per complex (`plan.rs`); a voxel costs one grid lookup
//! and a few box tests (`Index`).
use super::Building;
use crate::{BlockId as B, WorldSampleConfig};
use glam::Vec3;

mod carve;
mod arcades;
mod chasm;
mod collapse;
mod dress;
mod escape;
mod inhabited;
mod industry;
mod fine;
mod footprint;
mod gallery;
mod index;
mod job;
mod kit;
pub mod climb;
mod landmark;
mod maze;
mod outline;
mod passage;
mod plan;
pub mod purpose;
pub mod quest;
mod ruin;
mod siting;
pub mod sprawl;
pub(super) mod starry;
mod treasure;
#[cfg(test)]
mod tests;

pub use collapse::centre as fall_centre;
pub use job::Job;
pub use index::Index;
use index::CORR_BIT;
pub use outline::Outline;
pub use plan::generate;

pub(crate) fn fit_terrain(cfg: &WorldSampleConfig, c: Complex) -> Option<Complex> {
    if cfg.generator_version >= 39 { siting::fit(cfg, c) } else { Some(c) }
}

/// First generator with job-driven complexes.
pub const VERSION: u32 = crate::gates::DUNGEON_V2_GENERATOR;
/// First generator with arched corridors, wall niches, pillared galleries
/// and upper galleries in tall rooms.
pub const RICH: u32 = 36;
/// Height between levels, metres.
pub const LEVEL: f32 = 6.0;
/// Shell thickness around rooms and corridors, metres.
pub const WALL: f32 = 1.5;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// Foot of the shaft; the first safe floor.
    Entry,
    /// Two levels tall, balcony ring at the upper level, the job's landmark.
    Reveal,
    Ossuary,
    Crypt,
    Shrine,
    Barracks,
    Cistern,
    Sluice,
    Store,
    Forge,
    Foundry,
    Garden,
    Cells,
    Orrery,
    Library,
    Pitfall,
    Labyrinth,
    /// Split by a rift, crossed by bridges.
    Chasm,
    /// The objective: sealed in tombstone, entered through one puzzle room.
    Core,
    Scriptorium,
    Refectory,
    Infirmary,
    Armory,
}

impl Kind {
    pub fn is_puzzle(self) -> bool {
        matches!(self, Self::Pitfall | Self::Labyrinth)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Damage {
    Intact,
    /// A ceiling breach with a rubble cone; a crawl way stays open.
    Collapsed,
    /// Standing water over the floor.
    Flooded,
    /// Fungal soil, glowing caps and roots through the ceiling.
    Overgrown,
    /// A cave broke through one wall.
    Breach,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ceiling {
    /// Flat, with beams across the short span at every bay.
    Beams,
    /// Barrel vault with ribs landing on the piers.
    Ribbed,
    /// Stepped corbel vault.
    Corbel,
    /// Flat with coffers and an oculus; reveal halls only.
    Coffered,
}

#[derive(Clone, Debug)]
pub struct Room {
    pub x0: f32,
    pub x1: f32,
    pub z0: f32,
    pub z1: f32,
    pub floor: f32,
    /// Clear height at the walls.
    pub h: f32,
    pub level: u8,
    pub kind: Kind,
    pub damage: Damage,
    pub ceiling: Ceiling,
    pub outline: Outline,
    /// Depth of a cleft's rift, metres; zero elsewhere.
    pub rift: f32,
    /// A dead end that pays for the detour: a salvage cache on a plinth.
    pub cache: bool,
    /// Where a gallery's stair stands (`gallery::choose`).
    pub stair: u8,
    /// Tombstone shell: no digging into or out of this room.
    pub sealed: bool,
    /// Per-room hash salt for layouts.
    pub salt: u32,
}

impl Room {
    pub fn centre(&self) -> (f32, f32) {
        ((self.x0 + self.x1) * 0.5, (self.z0 + self.z1) * 0.5)
    }
    pub fn w(&self) -> f32 {
        self.x1 - self.x0
    }
    pub fn d(&self) -> f32 {
        self.z1 - self.z0
    }
    /// Space below the floor that belongs to the room (pits, basins, trenches).
    pub fn sub(&self) -> f32 {
        match self.kind {
            Kind::Pitfall => 3.0,
            Kind::Cistern | Kind::Sluice => 2.0,
            Kind::Foundry => 1.0,
            Kind::Reveal => 4.0,
            Kind::Chasm => self.rift + 1.0,
            Kind::Orrery if starry::plan(self) == starry::Plan::Islands => starry::depth(self),
            Kind::Orrery => 1.2,
            _ => 0.0,
        }
    }
    /// Highest point of the ceiling above the floor.
    pub fn top(&self) -> f32 {
        self.h + kit::rise(self) + 1.0
    }
    fn inside(&self, m: Vec3) -> bool {
        m.x >= self.x0 && m.x < self.x1 && m.z >= self.z0 && m.z < self.z1
            && m.y >= self.floor - self.sub() - 1.0 && m.y < self.floor + self.top()
    }
    fn in_shell(&self, m: Vec3) -> bool {
        m.x >= self.x0 - WALL && m.x < self.x1 + WALL && m.z >= self.z0 - WALL && m.z < self.z1 + WALL
            && m.y >= self.floor - self.sub() - 1.0 - WALL && m.y < self.floor + self.top() + WALL
    }
}

#[derive(Clone, Debug)]
pub struct Corr {
    pub x0: f32,
    pub x1: f32,
    pub z0: f32,
    pub z1: f32,
    pub along_x: bool,
    pub a0: f32,
    pub a1: f32,
    pub fa: f32,
    pub fb: f32,
    pub h: f32,
    /// Pointed (stepped) roof instead of a flat lintel.
    pub pointed: bool,
    /// Loose fill across the passage (a sealed or caved-in door).
    pub plug: Option<B>,
    /// Generator 699: a bronze climb halfway along (`climb`). A passage that
    /// rises a level has no ramp and steps at the bronze; a level passage
    /// keeps its floor and carries a bronze barrier.
    pub climb: bool,
}

impl Corr {
    /// On a climb passage: metres past the near bronze face. A step's face
    /// stands halfway along, facing the lower end; a barrier is centred there.
    pub fn past_cliff(&self, x: f32, z: f32) -> Option<f32> {
        let shape = climb::shape(self)?;
        let c = if self.along_x { x } else { z };
        let d = c - (self.a0 + self.a1) * 0.5;
        let toward_upper = (self.fb >= self.fa) == (self.a1 >= self.a0);
        Some(if toward_upper { d } else { -d } + if shape.step { 0.0 } else { climb::TOP * 0.5 })
    }
    /// The climb's own space: shafts, bronze and the headroom over a crest.
    fn in_tower(&self, m: Vec3, pad: f32) -> bool {
        climb::shape(self).is_some_and(|s| {
            self.past_cliff(m.x, m.z).is_some_and(|d| d >= -climb::SHAFT - pad && d < s.end + pad)
                && m.y >= s.lo - 1.0 - pad
                && m.y < s.roof + 1.0 + pad
        })
    }
    pub fn floor_at(&self, x: f32, z: f32) -> f32 {
        if let Some(d) = self.past_cliff(x, z)
            && (self.fb - self.fa).abs() >= climb::MIN_RISE
        {
            return if d >= 0.0 { self.hi() } else { self.lo() };
        }
        let c = if self.along_x { x } else { z };
        let span = self.a1 - self.a0;
        let t = if span.abs() < 1e-3 { 0.0 } else { ((c - self.a0) / span).clamp(0.0, 1.0) };
        self.fa + (self.fb - self.fa) * t
    }
    fn lo(&self) -> f32 {
        self.fa.min(self.fb)
    }
    fn hi(&self) -> f32 {
        self.fa.max(self.fb)
    }
    fn inside(&self, m: Vec3) -> bool {
        m.x >= self.x0 && m.x < self.x1 && m.z >= self.z0 && m.z < self.z1
            // A barrier's headroom stands above the passage's own band.
            && (self.climb || (m.y >= self.lo() - 1.0 && m.y < self.hi() + self.h + 1.0))
            && {
                let f = self.floor_at(m.x, m.z);
                (m.y >= f - 1.0 && m.y < f + self.h + 1.0) || self.in_tower(m, 0.0)
            }
    }
    fn in_shell(&self, m: Vec3) -> bool {
        let pad = 1.0;
        m.x >= self.x0 - pad && m.x < self.x1 + pad && m.z >= self.z0 - pad && m.z < self.z1 + pad && {
            let f = self.floor_at(m.x, m.z);
            (m.y >= f - 1.0 - pad && m.y < f + self.h + 1.0 + pad) || self.in_tower(m, pad)
        }
    }
}

/// Stone within two metres of a quest door is sealed, so a door cannot be dug around.
fn door_guard(k: &Corr, m: Vec3) -> bool {
    matches!(k.plug, Some(B::LockedDoor | B::BossDoor)) && {
        let along = if k.along_x { m.x } else { m.z };
        (along - (k.a0 + k.a1) * 0.5).abs() < 2.0
    }
}

/// The entry room's reading lectern: one floor voxel near the room's first corner.
fn quest_lectern(r: &Room, m: Vec3, v: f32) -> bool {
    let snap = |a: f32| (a / v).floor() * v;
    let (x, z) = (snap(r.x0 + 1.5), snap(r.z0 + 1.5));
    let fy = m.y - r.floor;
    (x..x + v).contains(&m.x) && (z..z + v).contains(&m.z) && (0.0..v).contains(&fy)
}

pub struct Complex {
    /// Generator version the complex was planned for.
    pub version: u32,
    pub job: Job,
    pub pal: job::Palette,
    pub seed: u32,
    pub ground: f32,
    pub rooms: Vec<Room>,
    pub corrs: Vec<Corr>,
    /// Shaft centre and the surface it climbs to.
    pub shaft: (f32, f32, f32),
    pub gatehouse: Building,
    pub entry: usize,
    pub reveal: usize,
    pub objective: Option<usize>,
    /// Two clear floor points for fights: near the core, and in the reveal hall.
    pub anchors: [Vec3; 2],
    /// Locks, keys and the lectern (generator 294); empty before.
    pub quest: quest::Quest,
    pub min: Vec3,
    pub max: Vec3,
    pub index: Index,
    pub(super) astral_link: std::cell::OnceCell<Option<super::AstralLink>>,
}

impl Complex {
    pub fn contains(&self, m: Vec3) -> bool {
        m.cmpge(self.min).all() && m.cmple(self.max).all()
    }

    pub fn sample(&self, cfg: &WorldSampleConfig, m: Vec3, height: i32) -> Option<B> {
        if !self.contains(m) {
            return None;
        }
        let v = cfg.voxel_meters();
        if let Some(b) = kit::shaft(self, m, v) {
            return Some(b);
        }
        let (sx, sz, top) = self.shaft;
        if m.y >= top - if cfg.generator_version >= 39 { 40.0 } else { 1.0 } {
            let built = self.gatehouse.sample_sited(
                Vec3::new(m.x - sx, m.y - top, m.z - sz),
                v,
                (height + 1) as f32 * v - top,
                if cfg.generator_version >= 39 { cfg.generator_version } else { 0 },
            );
            if built.is_some() || m.y >= top - 1.0 { return built; }
        }
        if cfg.generator_version < 39 && m.y > (height + 1) as f32 * v - 2.0 {
            return None;
        }
        let ids = self.index.at(m.x, m.z);
        for &id in ids.iter().filter(|id| *id & CORR_BIT == 0) {
            let r = &self.rooms[id as usize];
            if r.inside(m) {
                if self.quest.lectern == Some(id as usize) && quest_lectern(r, m, v) {
                    return Some(B::Lectern);
                }
                return Some(kit::room(self, r, m, v));
            }
        }
        for &id in ids.iter().filter(|id| *id & CORR_BIT != 0) {
            let c = &self.corrs[(id & !CORR_BIT) as usize];
            if c.inside(m) {
                let b = kit::corridor(self, c, m, v);
                // A corridor's roof and floor never open a seam in a seal.
                let sealed = || ids.iter().any(|&id| id & CORR_BIT == 0 && self.rooms[id as usize].sealed && self.rooms[id as usize].in_shell(m));
                return Some(if b.is_solid() && !b.is_seal() && (door_guard(c, m) || sealed()) { B::TombStone } else { b });
            }
        }
        for &id in ids.iter().filter(|id| *id & CORR_BIT == 0) {
            let r = &self.rooms[id as usize];
            if r.in_shell(m) {
                return Some(kit::shell(self, r, m, v));
            }
        }
        for &id in ids.iter().filter(|id| *id & CORR_BIT != 0) {
            let k = &self.corrs[(id & !CORR_BIT) as usize];
            if k.in_shell(m) {
                if door_guard(k, m) {
                    return Some(B::TombStone);
                }
                return Some(if self.version >= RICH { passage::shell(self, k, m, v) } else { kit::stone(self, m, v) });
            }
        }
        None
    }

    /// Name for the HUD at a point, if it is inside this complex.
    pub fn name_at(&self, p: Vec3) -> Option<&'static str> {
        if !(self.contains(p) && p.y < self.ground - 2.0) {
            return None;
        }
        for r in &self.rooms {
            let inside = p.x >= r.x0 && p.x < r.x1 && p.z >= r.z0 && p.z < r.z1;
            if inside && p.y >= r.floor - r.sub() && p.y < r.floor + r.top() {
                return Some(match r.kind {
                    Kind::Labyrinth => "Labyrinth of False Walls",
                    Kind::Pitfall => "Hall of the Hollow Floor",
                    Kind::Orrery => "Hall of Wandering Stars",
                    Kind::Chasm => "The Cleft",
                    Kind::Core => "The sealed vault",
                    Kind::Library => "The old library",
                    Kind::Scriptorium => "The mapmakers' scriptorium",
                    Kind::Refectory => "The deserted refectory",
                    Kind::Infirmary => "The old infirmary",
                    Kind::Armory => "The garrison armory",
                    _ => self.job.name(),
                });
            }
        }
        Some(self.job.name())
    }

    /// 0..1 inside an orrery room, fading in over the doorway.
    pub fn cosmos_at(&self, p: Vec3) -> f32 {
        let mut best = 0.0f32;
        for r in self.rooms.iter().filter(|r| r.kind == Kind::Orrery) {
            let fy = p.y - r.floor;
            if fy < -r.sub() - 0.5 || fy > r.top() {
                continue;
            }
            let inset = (p.x - r.x0).min(r.x1 - p.x).min(p.z - r.z0).min(r.z1 - p.z);
            let t = ((inset + 1.5) / 4.0).clamp(0.0, 1.0);
            best = best.max(t * t * (3.0 - 2.0 * t));
        }
        best
    }

    pub fn shrine_at(&self, p: Vec3) -> bool {
        self.rooms.iter().any(|r| r.kind == Kind::Shrine && r.inside(p)
            && (r.floor..r.floor + r.top()).contains(&p.y)
            && outline::depth(r, p.x - r.x0, p.z - r.z0) > 0.0)
    }
}
/// Extra side-room chests change generated blocks and require a new world.
pub const TREASURE_VERSION: u32 = crate::planetary::JOINTED_CANYON_GENERATOR;
