//! Fixed-step conveyor surface and pass filter for dropped stacks (MP20-18).
//! Rows live in assets/entity_transport.ron; behaviour runs only with the
//! `automation` system on. Stacks in chunks that are not simulation-resident
//! are skipped, and at most `scan_per_step` stacks are examined per step, so
//! idle and unloaded work stays bounded. Moves never split or merge stacks,
//! so counts are conserved and processing order does not change results.
use super::{BlockId, World, chunk_coord_from_world_block, inventory::Item};
use glam::{IVec3, Vec3};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
pub enum Pass { Blocks, Other, All, None }

#[derive(Clone, Debug, serde::Deserialize)]
pub struct Surface { pub block: BlockId, pub push: (i32, i32), pub speed: f32 }

#[derive(Clone, Debug, serde::Deserialize)]
pub struct Filter { pub block: BlockId, pub pass: Pass }

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Table { pub scan_per_step: usize, pub surfaces: Vec<Surface>, pub filters: Vec<Filter> }

const TABLE_RON: &str = include_str!("../../../../assets/entity_transport.ron");
/// A malformed table leaves every block inert instead of aborting the game.
static TABLE: std::sync::LazyLock<Table> =
    std::sync::LazyLock::new(|| ron::from_str(TABLE_RON).unwrap_or_default());

pub fn table() -> &'static Table { &TABLE }

impl Pass {
    pub fn admits(self, item: Item) -> bool {
        match self {
            Pass::All => true,
            Pass::None => false,
            Pass::Blocks => matches!(item, Item::Block(_)),
            Pass::Other => !matches!(item, Item::Block(_)),
        }
    }
}

/// What a stack moving out of `cell` along `dir` meets in the next cell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step { Open, Blocked, Through(IVec3) }

/// Traversal predicate: open cells admit any stack, a filter admits only
/// what its row passes and only into an open cell beyond, other solids stop.
pub fn traverse(table: &Table, get: impl Fn(IVec3) -> BlockId, next: IVec3, dir: IVec3, item: Item) -> Step {
    let block = get(next);
    if let Some(f) = table.filters.iter().find(|f| f.block == block) {
        let beyond = next + dir;
        return if f.pass.admits(item) && !get(beyond).is_solid() { Step::Through(beyond) } else { Step::Blocked };
    }
    if block.is_solid() { Step::Blocked } else { Step::Open }
}

/// Read-only view for the headless op: surface rows and the first stacks.
pub fn observe(world: &World, limit: usize) -> serde_json::Value {
    let t = table();
    let surfaces: Vec<_> = t.surfaces.iter().map(|s| serde_json::json!({"block":format!("{:?}", s.block),"push":[s.push.0,s.push.1],"speed":s.speed})).collect();
    let drops: Vec<_> = world.inventory.dropped.iter().take(limit).map(|d| {
        let cell = (d.pos / world.voxel_scale.meters()).floor().as_ivec3();
        let on = t.surfaces.iter().any(|s| s.block == world.get(cell - IVec3::Y));
        serde_json::json!({"item":d.stack.item.name(),"count":d.stack.count,"pos":[d.pos.x,d.pos.y,d.pos.z],"on_surface":on})
    }).collect();
    serde_json::json!({"scan_per_step":t.scan_per_step,"surface_count":t.surfaces.len(),"filter_count":t.filters.len(),
        "automation":world.rules.systems.enabled("automation"),"surfaces":surfaces,"drop_count":world.inventory.dropped.len(),"drops":drops})
}

pub fn tick(world: &mut World, dt: f32) {
    let dt = dt.clamp(0.0, 0.05);
    let table = table();
    if dt == 0.0 || table.surfaces.is_empty() || !world.rules.systems.enabled("automation") { return; }
    let scale = world.voxel_scale.meters();
    let count = world.inventory.dropped.len().min(table.scan_per_step);
    for i in 0..count {
        let drop = &world.inventory.dropped[i];
        let (pos, item) = (drop.pos, drop.stack.item);
        let cell = (pos / scale).floor().as_ivec3();
        if !world.chunks.contains_key(&chunk_coord_from_world_block(cell)) { continue; }
        let Some(s) = table.surfaces.iter().find(|s| s.block == world.get(cell - IVec3::Y)) else { continue };
        let dir = IVec3::new(s.push.0.signum(), 0, s.push.1.signum());
        if dir == IVec3::ZERO || !(s.speed > 0.0) { continue; }
        let moved = pos + dir.as_vec3() * (s.speed * dt).min(scale * 0.5);
        let next = (moved / scale).floor().as_ivec3();
        let to = if next == cell { Some(moved) } else {
            match traverse(table, |p| world.get(p), next, dir, item) {
                Step::Open => Some(moved),
                Step::Blocked => None,
                Step::Through(beyond) => Some(moved + (beyond - next).as_vec3() * scale),
            }
        };
        if let Some(to) = to { world.inventory.dropped[i].pos = Vec3::new(to.x, pos.y, to.z); }
    }
}
