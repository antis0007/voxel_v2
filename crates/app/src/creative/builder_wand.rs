use super::{RaycastTarget, World, WorldSampleConfig};
use glam::IVec3;
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::{HashSet, VecDeque},
    sync::Arc,
};

pub const MAX_LAYERS: u8 = 8;
// Keep the full stroke within the multiplayer edit queue, even at 0.25 m.
pub const MAX_CELLS: usize = 4096;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Spread {
    #[default]
    Face,
    Row,
    Column,
}

impl Spread {
    pub const ALL: [Self; 3] = [Self::Face, Self::Row, Self::Column];

    pub fn label(self) -> &'static str {
        match self {
            Self::Face => "Face",
            Self::Row => "Row",
            Self::Column => "Column",
        }
    }

    pub fn cycle(self, delta: i32) -> Self {
        let count = Self::ALL.len() as i32;
        Self::ALL[((self as i32 + delta.rem_euclid(count)).rem_euclid(count)) as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub spread: Spread,
    pub match_material: bool,
    pub layers: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            spread: Spread::Face,
            match_material: true,
            layers: 1,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PlanKey {
    world: WorldSampleConfig,
    revision: u64,
    ray: RaycastTarget,
    settings: Settings,
    faces: usize,
}

#[derive(Clone, Debug, Default)]
pub(super) struct PlanCache(RefCell<Option<(PlanKey, Arc<[IVec3]>)>>);

impl PlanCache {
    pub(super) fn cells(
        &self,
        world: &World,
        ray: RaycastTarget,
        settings: Settings,
        faces: usize,
    ) -> Arc<[IVec3]> {
        let key = PlanKey {
            world: world.sample_config(),
            revision: world.revision(),
            ray,
            settings,
            faces,
        };
        if let Some((cached, cells)) = self.0.borrow().as_ref()
            && *cached == key
        {
            return Arc::clone(cells);
        }
        let cells: Arc<[IVec3]> = targets(world, ray, settings, faces).into();
        *self.0.borrow_mut() = Some((key, Arc::clone(&cells)));
        cells
    }

    pub(super) fn clear(&self) {
        *self.0.borrow_mut() = None;
    }
}

pub(super) fn targets(
    world: &World,
    ray: RaycastTarget,
    settings: Settings,
    faces: usize,
) -> Vec<IVec3> {
    let (Some(hit), Some(place)) = (ray.hit, ray.place) else {
        return Vec::new();
    };
    let normal = place - hit;
    if normal.abs().element_sum() != 1 {
        return Vec::new();
    }

    let layers = usize::from(settings.layers.clamp(1, MAX_LAYERS));
    let face_limit = faces.min(MAX_CELLS / layers);
    let source = world.get(hit);
    let open = |p| {
        let block = world.get(p);
        block.is_empty() || block.is_liquid()
    };
    let exposed = |p| {
        let block = world.get(p);
        (if settings.match_material {
            block == source
        } else {
            block.is_solid()
        }) && open(p + normal)
    };
    if face_limit == 0
        || source.is_empty()
        || source.is_liquid()
        || (!settings.match_material && !source.is_solid())
        || !open(place)
    {
        return Vec::new();
    }

    // On a wall, rows run horizontally and columns vertically. On floors and
    // ceilings they run along X and Z respectively.
    let row = if normal.x == 0 { IVec3::X } else { IVec3::Z };
    let column = if normal.y == 0 { IVec3::Y } else { IVec3::Z };
    let directions: &[_] = match settings.spread {
        Spread::Face => &[row, -row, column, -column],
        Spread::Row => &[row, -row],
        Spread::Column => &[column, -column],
    };
    let mut visited = HashSet::from([hit]);
    let mut queue = VecDeque::from([hit]);
    let mut cells = Vec::new();
    for index in 0..face_limit {
        let Some(support) = queue.pop_front() else {
            break;
        };
        let first = support + normal;
        cells.push(first);
        for layer in 1..layers {
            let cell = first + normal * layer as i32;
            if !open(cell) {
                break;
            }
            cells.push(cell);
        }
        if index + 1 == face_limit {
            break;
        }
        // Grow only along exposed supports. An occluded strip breaks the face.
        for &direction in directions {
            let neighbor = support + direction;
            if visited.insert(neighbor) && exposed(neighbor) {
                queue.push_back(neighbor);
            }
        }
    }
    cells
}
