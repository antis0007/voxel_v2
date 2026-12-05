//! Containment is derived from committed shield blocks. A room edit discards
//! only the affected scan. Exposure always reads the live blocks, including
//! while room certification is pending.
use super::World;
use crate::world::{BlockId, chunk_coord_from_world_block};
use glam::{IVec3, Vec3};
use std::collections::{HashMap, VecDeque};

mod graph;
use graph::{Bounds, Scan, Sections};

pub(super) const RANGE_M: f32 = 8.0;
const ROOM_RADIUS_M: f32 = 12.0;
const CONCRETE_QUARTERS: usize = 6;
pub(crate) const CONCRETE_SHIELD_M: f32 = CONCRETE_QUARTERS as f32 / 4.0;
const ROOM_LIMIT: usize = super::MAX_TAP_LINKS + 64;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Material {
    Open,
    OpenDoor,
    Concrete,
    Shield,
}

fn material(block: BlockId) -> Material {
    match block {
        BlockId::SteelPlate | BlockId::PowerCable | BlockId::WindowGlass => Material::Shield,
        BlockId::Concrete => Material::Concrete,
        _ => match engine_content::fittings::state(block).filter(|state| state.shielded) {
            Some(state) if state.open => Material::OpenDoor,
            Some(_) => Material::Shield,
            None => Material::Open,
        },
    }
}

pub(super) fn shields(block: BlockId) -> bool {
    material(block) == Material::Shield
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Breach {
    Opening { cell: IVec3, direction: IVec3 },
    Concrete(IVec3),
}

#[derive(Clone, Copy, Default)]
pub(super) enum Status {
    #[default]
    Pending,
    Sealed,
    Open(Option<Breach>),
}

impl Status {
    pub(super) fn extraction_fault(self) -> Option<&'static str> {
        match self {
            Self::Pending => Some("Checking Shielding"),
            Self::Sealed => None,
            Self::Open(Some(Breach::Concrete(_))) => Some("Thin Shielding"),
            Self::Open(Some(Breach::Opening { .. })) => Some("Shield Breach"),
            Self::Open(None) => Some("Containment Open"),
        }
    }
}

struct Room {
    status: Status,
    last_request: u64,
    faults: [Option<Breach>; 3],
    was_sealed: bool,
    damage: Damage,
    next_tone: u64,
    reads: Option<Bounds>,
}

#[derive(Default)]
enum Damage {
    #[default]
    None,
    Local(Breach),
    Multiple,
}

impl Damage {
    fn record(&mut self, cell: IVec3, core: IVec3, before: BlockId, after: BlockId, vm: f32) {
        let weakened = matches!(
            (material(before), material(after)),
            (
                Material::Shield,
                Material::Open | Material::OpenDoor | Material::Concrete
            ) | (Material::Concrete, Material::Open | Material::OpenDoor)
        );
        if !weakened {
            return;
        }
        let breach = if after == BlockId::Concrete {
            Breach::Concrete(cell)
        } else if let Some(door) =
            engine_content::fittings::state(before).filter(|door| door.shielded)
        {
            let step = engine_content::fittings::step(vm);
            let base = engine_content::fittings::anchor(cell, step)
                - IVec3::Y * step * i32::from(door.upper);
            let axis = if door.z { IVec3::X } else { IVec3::Z };
            let direction = if axis.dot(base - core) < 0 {
                -axis
            } else {
                axis
            };
            Breach::Opening {
                cell: base,
                direction,
            }
        } else {
            let outward = cell - core;
            let axis = outward.abs();
            let direction = if axis.x >= axis.y && axis.x >= axis.z {
                IVec3::X
            } else if axis.y >= axis.z {
                IVec3::Y
            } else {
                IVec3::Z
            };
            let direction = if direction.dot(outward) < 0 {
                -direction
            } else {
                direction
            };
            Breach::Opening { cell, direction }
        };
        match self {
            Self::None => *self = Self::Local(breach),
            Self::Local(previous) if *previous != breach => *self = Self::Multiple,
            _ => {}
        }
    }
}

#[derive(Default)]
pub(crate) struct Rooms {
    config: Option<engine_worldgen::WorldSampleConfig>,
    entries: HashMap<IVec3, Room>,
    chunks: HashMap<IVec3, Vec<IVec3>>,
    pending: VecDeque<IVec3>,
    active: Option<IVec3>,
    scan: Scan,
    sections: Sections,
    tick: u64,
    pub(super) tap_activity: Option<Vec<super::TapActivity>>,
}

fn radius(vm: f32) -> i32 {
    (ROOM_RADIUS_M / vm).ceil() as i32
}

impl Rooms {
    pub(crate) fn edit(&mut self, cell: IVec3, before: BlockId, after: BlockId, vm: f32) {
        if self.entries.is_empty() {
            return;
        }
        let core_changed =
            before != after && (before == BlockId::Crystal || after == BlockId::Crystal);
        let topology_changed = before != after
            && (material(before) != material(after) || material(after) == Material::OpenDoor);
        if !topology_changed && !core_changed {
            return;
        }
        if topology_changed {
            self.sections.invalidate(cell);
        }
        let Some(cores) = self.chunks.get(&chunk_coord_from_world_block(cell)) else {
            return;
        };
        let radius = radius(vm);
        for &core in cores {
            if cell != core
                && (!topology_changed || !Bounds::around(core, radius).contains_cell(cell))
            {
                continue;
            }
            let Some(entry) = self.entries.get_mut(&core) else {
                continue;
            };
            let previously_read = entry.reads.is_none_or(|bounds| bounds.contains_cell(cell));
            if !previously_read && !matches!(entry.status, Status::Pending) {
                continue;
            }
            if entry.was_sealed && previously_read {
                entry.damage.record(cell, core, before, after, vm);
            }
            // Move an interrupted scan behind the other requests. Edits
            // to an already queued room never duplicate its queue entry.
            if self.active == Some(core)
                && self
                    .scan
                    .reads
                    .is_some_and(|bounds| bounds.contains_cell(cell))
            {
                self.active = None;
                self.pending.push_back(core);
            }
            if !matches!(entry.status, Status::Pending) {
                entry.status = Status::Pending;
                self.pending.push_back(core);
            }
        }
    }

    fn request(&mut self, cfg: engine_worldgen::WorldSampleConfig, core: IVec3) {
        if self.config != Some(cfg) {
            *self = Self {
                config: Some(cfg),
                ..Self::default()
            };
        }
        if let Some(entry) = self.entries.get_mut(&core) {
            entry.last_request = self.tick;
            return;
        }
        let radius = radius(cfg.voxel_meters());
        if self.entries.len() >= ROOM_LIMIT {
            let Some(oldest) = self
                .entries
                .iter()
                .filter(|(_, entry)| !matches!(entry.status, Status::Pending))
                .min_by_key(|(p, entry)| (entry.last_request, p.to_array()))
                .map(|(&p, _)| p)
            else {
                // Requests from live taps and nearby players retry each tick.
                return;
            };
            self.entries.remove(&oldest);
            for chunk in Bounds::around(oldest, radius).chunks() {
                if let std::collections::hash_map::Entry::Occupied(mut entry) =
                    self.chunks.entry(chunk)
                {
                    entry.get_mut().retain(|&p| p != oldest);
                    if entry.get().is_empty() {
                        entry.remove();
                    }
                }
            }
        }
        for chunk in Bounds::around(core, radius).chunks() {
            self.chunks.entry(chunk).or_default().push(core);
        }
        self.entries.insert(
            core,
            Room {
                status: Status::Pending,
                last_request: self.tick,
                faults: [None; 3],
                was_sealed: false,
                damage: Damage::None,
                next_tone: 0,
                reads: None,
            },
        );
        self.pending.push_back(core);
    }
}

pub(super) fn request(world: &World, core: IVec3) {
    world
        .hedron_rooms
        .borrow_mut()
        .request(world.sample_config(), core);
}

pub(super) fn source_tone(world: &World, core: IVec3, seconds: f32) -> bool {
    let mut rooms = world.hedron_rooms.borrow_mut();
    let tick = rooms.tick;
    let Some(room) = rooms.entries.get_mut(&core) else {
        return false;
    };
    if tick < room.next_tone {
        return false;
    }
    room.next_tone = tick.saturating_add((seconds / crate::simulation::STEP_SECONDS).ceil() as u64);
    true
}

pub(super) fn status(world: &World, core: IVec3) -> Status {
    let rooms = world.hedron_rooms.borrow();
    if rooms.config.is_none() || rooms.config != Some(world.sample_config()) {
        return Status::Pending;
    }
    rooms
        .entries
        .get(&core)
        .map_or(Status::Pending, |entry| entry.status)
}

pub(super) fn fault_history(world: &World, core: IVec3) -> [Option<Breach>; 3] {
    let rooms = world.hedron_rooms.borrow();
    if rooms.config != Some(world.sample_config()) {
        return [None; 3];
    }
    rooms
        .entries
        .get(&core)
        .map_or([None; 3], |entry| entry.faults)
}

pub(super) fn advance(world: &World) -> Option<IVec3> {
    let mut rooms = world.hedron_rooms.borrow_mut();
    if rooms.config.is_none() {
        return None;
    }
    rooms.tick = rooms.tick.wrapping_add(1);
    if (rooms.active.is_none() && rooms.pending.is_empty())
        || rooms.config != Some(world.sample_config())
    {
        return None;
    }
    let radius = radius(world.voxel_scale.meters());
    if rooms.active.is_none() {
        let core = rooms.pending.pop_front()?;
        rooms.scan.restart();
        rooms.active = Some(core);
    }
    let core = rooms.active?;
    let Rooms {
        scan,
        sections,
        entries,
        active,
        ..
    } = &mut *rooms;
    let status = scan.advance(world, core, Bounds::around(core, radius), sections)?;
    let Some(room) = entries.get_mut(&core) else {
        *active = None;
        return None;
    };
    let damage = std::mem::take(&mut room.damage);
    let status = match (status, damage) {
        (Status::Open(_), Damage::Local(breach)) => Status::Open(Some(breach)),
        _ => status,
    };
    let mut alarm = None;
    if let Status::Open(Some(breach)) = status {
        if room.was_sealed || room.faults[0] != Some(breach) {
            room.faults.rotate_right(1);
            room.faults[0] = Some(breach);
        }
        if room.was_sealed {
            alarm = Some(match breach {
                Breach::Opening { cell, .. } | Breach::Concrete(cell) => cell,
            });
        }
    }
    room.was_sealed = matches!(status, Status::Sealed);
    room.reads = scan.reads;
    room.status = status;
    *active = None;
    alarm
}

/// Integrate actual distances through crossed voxels. A completely sealed
/// room and a partially built shield both use this same exposure rule.
pub(super) fn transmission(world: &World, from: Vec3, to: Vec3) -> f32 {
    let vm = world.voxel_scale.meters();
    let delta = to - from;
    let length = delta.length();
    if length <= f32::EPSILON {
        return 1.0;
    }
    let direction = delta / length;
    let origin = from / vm;
    let mut cell = origin.floor().as_ivec3();
    let mut next = Vec3::splat(f32::INFINITY);
    let mut interval = next;
    let mut step = IVec3::ZERO;
    for axis in 0..3 {
        let d = direction[axis];
        if d != 0.0 {
            step[axis] = if d > 0.0 { 1 } else { -1 };
            let plane = cell[axis] + i32::from(d > 0.0);
            next[axis] = ((plane as f32 - origin[axis]) * vm / d).max(0.0);
            interval[axis] = vm / d.abs();
        }
    }
    let mut concrete = 0.0;
    let mut masonry = 0.0;
    let mut distance = 0.0;
    loop {
        let axis = if next.x <= next.y && next.x <= next.z {
            0
        } else if next.y <= next.z {
            1
        } else {
            2
        };
        let end = next[axis].min(length);
        if end > distance {
            let block = world.get(cell);
            let thickness = end - distance;
            match material(block) {
                Material::Shield => return 0.0,
                Material::Concrete => {
                    concrete += thickness;
                    if concrete >= CONCRETE_SHIELD_M {
                        return 0.0;
                    }
                }
                Material::Open if block.is_solid() && block != BlockId::Crystal => {
                    masonry += thickness
                }
                _ => {}
            }
        }
        if end >= length {
            break;
        }
        distance = end;
        next[axis] += interval[axis];
        cell[axis] += step[axis];
    }
    (1.0 - concrete / CONCRETE_SHIELD_M) * 0.55_f32.powf(masonry)
}
