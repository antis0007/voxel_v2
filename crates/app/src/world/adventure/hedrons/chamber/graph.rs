//! Open cells in a section share a vertex when they touch by a face. Concrete
//! keeps one vertex per voxel so resistance accumulates along the actual route.
use super::{Breach, CONCRETE_QUARTERS, Material, Status, World, material};
use crate::world::{BlockId, chunk_coord_from_world_block, factory::DIRS};
use glam::IVec3;
use std::collections::HashMap;

const SIDE: i32 = 4;
const CELL_COUNT: usize = (SIDE * SIDE * SIDE) as usize;
const BLOCKED: u8 = u8::MAX;
const CACHE_SLOTS: usize = 4096;
const SECTION_REBUILDS: usize = 12;
const EDGES_PER_TICK: usize = 4096;

fn section_at(cell: IVec3) -> IVec3 {
    cell.div_euclid(IVec3::splat(SIDE))
}

fn offset(index: usize) -> IVec3 {
    IVec3::new(
        index as i32 % SIDE,
        index as i32 / SIDE % SIDE,
        index as i32 / (SIDE * SIDE),
    )
}

fn index(cell: IVec3) -> usize {
    let local = cell.rem_euclid(IVec3::splat(SIDE));
    (local.x + SIDE * (local.y + SIDE * local.z)) as usize
}

#[derive(Clone, Copy)]
pub(super) struct Bounds {
    min: IVec3,
    max: IVec3,
}

impl Bounds {
    pub(super) fn around(core: IVec3, radius: i32) -> Self {
        Self {
            min: section_at(core - IVec3::splat(radius)),
            max: section_at(core + IVec3::splat(radius)),
        }
    }

    fn include(reads: &mut Option<Self>, section: IVec3) {
        let bounds = reads.get_or_insert(Self {
            min: section,
            max: section,
        });
        bounds.min = bounds.min.min(section);
        bounds.max = bounds.max.max(section);
    }

    fn contains_section(&self, section: IVec3) -> bool {
        section.cmpge(self.min).all() && section.cmple(self.max).all()
    }

    pub(super) fn contains_cell(&self, cell: IVec3) -> bool {
        self.contains_section(section_at(cell))
    }

    pub(super) fn chunks(&self) -> impl Iterator<Item = IVec3> {
        let min = chunk_coord_from_world_block(self.min * SIDE);
        let max = chunk_coord_from_world_block(self.max * SIDE + IVec3::splat(SIDE - 1));
        (min.x..=max.x).flat_map(move |x| {
            (min.y..=max.y).flat_map(move |y| (min.z..=max.z).map(move |z| IVec3::new(x, y, z)))
        })
    }
}

#[derive(Clone, Copy)]
struct Section {
    label: [u8; CELL_COUNT],
    concrete: u64,
    doors_x: u64,
    doors_z: u64,
    exits: [u64; 6],
}

impl Section {
    fn build(world: &World, section: IVec3) -> Self {
        let mut layout = Self {
            label: [BLOCKED; CELL_COUNT],
            concrete: 0,
            doors_x: 0,
            doors_z: 0,
            exits: [0; 6],
        };
        let mut unvisited = 0u64;
        for i in 0..CELL_COUNT {
            let block = world.get(section * SIDE + offset(i));
            let bit = 1 << i;
            match material(block) {
                Material::Shield => {}
                Material::Concrete => {
                    layout.label[i] = i as u8;
                    layout.concrete |= bit;
                }
                Material::Open => unvisited |= bit,
                Material::OpenDoor => {
                    let Some(door) = engine_content::fittings::state(block) else {
                        continue;
                    };
                    if door.z {
                        layout.doors_x |= bit;
                    } else {
                        layout.doors_z |= bit;
                    }
                    layout.label[i] = i as u8;
                }
            }
        }

        while unvisited != 0 {
            let label = unvisited.trailing_zeros() as u8;
            let mut pending = 1 << label;
            unvisited &= !pending;
            while pending != 0 {
                let i = pending.trailing_zeros() as usize;
                pending &= pending - 1;
                layout.label[i] = label;
                for dir in DIRS {
                    let p = offset(i) + dir;
                    if p.min_element() < 0 || p.max_element() >= SIDE {
                        continue;
                    }
                    let bit = 1 << index(p);
                    pending |= unvisited & bit;
                    unvisited &= !bit;
                }
            }
        }
        for (i, &label) in layout.label.iter().enumerate() {
            if label == BLOCKED {
                continue;
            }
            for (side, dir) in DIRS.into_iter().enumerate() {
                let p = offset(i) + dir;
                if p.min_element() < 0 || p.max_element() >= SIDE {
                    layout.exits[side] |= 1 << i;
                } else {
                    let next = layout.label[index(p)];
                    if next != label && next != BLOCKED {
                        layout.exits[side] |= 1 << i;
                    }
                }
            }
        }
        layout
    }

    fn component(&self, label: u8) -> u64 {
        self.label.iter().enumerate().fold(0, |mask, (i, &value)| {
            mask | (u64::from(value == label) << i)
        })
    }

    fn breach(&self, i: usize, cell: IVec3, core: IVec3) -> Option<Breach> {
        let bit = 1 << i;
        if self.concrete & bit != 0 {
            return Some(Breach::Concrete(cell));
        }
        let axis = if self.doors_x & bit != 0 {
            IVec3::X
        } else if self.doors_z & bit != 0 {
            IVec3::Z
        } else {
            return None;
        };
        let direction = if axis.dot(cell - core) < 0 {
            -axis
        } else {
            axis
        };
        Some(Breach::Opening { cell, direction })
    }
}

#[derive(Default)]
pub(super) struct Sections(Vec<Option<(IVec3, Section)>>);

impl Sections {
    fn slot(section: IVec3) -> usize {
        let [x, y, z] = section.to_array().map(|axis| axis as u32);
        let key =
            x.wrapping_mul(0x9e37_79b1) ^ y.wrapping_mul(0x85eb_ca77) ^ z.wrapping_mul(0xc2b2_ae3d);
        engine_core::hash::hash_u32(key) as usize % CACHE_SLOTS
    }

    pub(super) fn invalidate(&mut self, cell: IVec3) {
        let section = section_at(cell);
        if let Some(slot) = self.0.get_mut(Self::slot(section))
            && slot.as_ref().is_some_and(|(key, _)| *key == section)
        {
            *slot = None;
        }
    }

    fn get(&mut self, world: &World, section: IVec3, builds: &mut usize) -> Option<Section> {
        let slot = Self::slot(section);
        if let Some(Some((key, layout))) = self.0.get(slot)
            && *key == section
        {
            return Some(*layout);
        }
        if *builds == 0 {
            return None;
        }
        *builds -= 1;
        if self.0.is_empty() {
            self.0.resize(CACHE_SLOTS, None);
        }
        let layout = Section::build(world, section);
        self.0[slot] = Some((section, layout));
        Some(layout)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Vertex {
    section: IVec3,
    label: u8,
}

#[derive(Clone, Copy)]
struct Route {
    vertex: Vertex,
    breach: Option<Breach>,
}

struct Expansion {
    route: Route,
    layout: Section,
    exits: [u64; 6],
    cost: usize,
}

impl Expansion {
    fn exit(&self) -> Option<(usize, usize)> {
        self.exits
            .iter()
            .enumerate()
            .find_map(|(side, &mask)| (mask != 0).then(|| (side, mask.trailing_zeros() as usize)))
    }
}

#[derive(Default)]
pub(super) struct Scan {
    start: bool,
    frontier: [Vec<Route>; CONCRETE_QUARTERS],
    reached: HashMap<Vertex, usize>,
    expansion: Option<Expansion>,
    pub(super) reads: Option<Bounds>,
}

impl Scan {
    pub(super) fn restart(&mut self) {
        self.reached.clear();
        self.frontier.iter_mut().for_each(Vec::clear);
        self.expansion = None;
        self.reads = None;
        self.start = true;
    }

    fn push(&mut self, route: Route, cost: usize) {
        self.reached.insert(route.vertex, cost);
        self.frontier[cost].push(route);
    }

    pub(super) fn advance(
        &mut self,
        world: &World,
        core: IVec3,
        bounds: Bounds,
        sections: &mut Sections,
    ) -> Option<Status> {
        let concrete_cost = (world.voxel_scale.meters() * 4.0) as usize;
        let mut builds = SECTION_REBUILDS;
        if self.start {
            let section = section_at(core);
            Bounds::include(&mut self.reads, section);
            if world.get(core) != BlockId::Crystal {
                return Some(Status::Open(None));
            }
            let layout = sections.get(world, section, &mut builds)?;
            let vertex = Vertex {
                section,
                label: layout.label[index(core)],
            };
            self.push(
                Route {
                    vertex,
                    breach: None,
                },
                0,
            );
            self.start = false;
        }

        for _ in 0..EDGES_PER_TICK {
            if self
                .expansion
                .as_ref()
                .is_none_or(|job| job.exit().is_none())
            {
                let Some((cost, route)) = self
                    .frontier
                    .iter()
                    .enumerate()
                    .find_map(|(cost, bucket)| bucket.last().map(|&route| (cost, route)))
                else {
                    return Some(Status::Sealed);
                };
                if self.reached[&route.vertex] != cost {
                    self.frontier[cost].pop();
                    continue;
                }
                Bounds::include(&mut self.reads, route.vertex.section);
                let layout = sections.get(world, route.vertex.section, &mut builds)?;
                self.frontier[cost].pop();
                let component = layout.component(route.vertex.label);
                self.expansion = Some(Expansion {
                    route,
                    layout,
                    exits: layout.exits.map(|mask| mask & component),
                    cost,
                });
                continue;
            }

            let Some(job) = self.expansion.as_mut() else {
                continue;
            };
            let from = job.route.vertex;
            let Some((side, local)) = job.exit() else {
                continue;
            };
            let cell = from.section * SIDE + offset(local);
            let target = cell + DIRS[side];
            let section = section_at(target);
            if !bounds.contains_section(section) {
                return Some(Status::Open(job.route.breach));
            }
            let layout = if section == from.section {
                job.layout
            } else {
                Bounds::include(&mut self.reads, section);
                sections.get(world, section, &mut builds)?
            };
            job.exits[side] &= job.exits[side] - 1;

            let i = index(target);
            let label = layout.label[i];
            let vertex = Vertex { section, label };
            if label == BLOCKED || vertex == from {
                continue;
            }
            let thickness = if layout.concrete & (1 << i) == 0 {
                0
            } else {
                concrete_cost
            };
            let cost = job.cost + thickness;
            if cost < CONCRETE_QUARTERS && self.reached.get(&vertex).is_none_or(|&old| cost < old) {
                let breach = job.route.breach.or_else(|| layout.breach(i, target, core));
                self.push(Route { vertex, breach }, cost);
            }
        }
        None
    }
}
