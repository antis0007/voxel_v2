//! What the kernel is shown of the legacy world. Classes that have migrated come in as themselves;
//! everything else is either empty space or an inert wall, so the kernel can neither move nor
//! react a cell that the legacy rules still own.
use super::super::{cellular, residency::Residency};
use crate::world::{BlockId as B, CHUNK_SIZE, World};
use engine_core::material::MovementClass;
use engine_sim::{BRICK_CELLS, BRICK_SIZE, BRICKS_PER_AXIS, Cell};
use glam::IVec3;
use std::sync::LazyLock;

/// Cells the kernel moves in this slice: the grains the legacy rule moved, as long as the material
/// table still calls them loose powder. Paydirt is loose in the table and was never moved by the
/// legacy rule, so it stays a wall here until its own fixture.
pub(crate) fn owned(block: B) -> bool {
    matches!(block, B::Sand | B::Gravel | B::Ash | B::Fallout) && block.sim().class == MovementClass::Powder
}

/// What the legacy powder rule falls into, and so what the kernel sees as empty space.
pub(super) fn passable(block: B) -> bool {
    matches!(block, B::Air | B::Water)
}

/// The material every legacy-owned cell is shown as: solid, inert, in no reaction.
pub(super) fn wall() -> u8 {
    B::Bedrock.sim_byte()
}

/// Mirror material per block id: 0 for empty space, `wall()`, or an owned powder's sim row.
static MATERIAL: LazyLock<Box<[u8]>> = LazyLock::new(|| {
    (0..B::COUNT as u32)
        .map(B::from_u32)
        .map(|block| if passable(block) { 0 } else if owned(block) { block.sim_byte() } else { wall() })
        .collect()
});

/// Whether a mirror cell is one of the kernel's powders.
pub(super) fn is_powder(cell: Cell) -> bool {
    cell.volume != 0 && cell.material != wall()
}

/// First cell of a brick, chunk-local.
pub(super) fn brick_origin(brick: u8) -> IVec3 {
    let (b, per) = (i32::from(brick), BRICKS_PER_AXIS);
    IVec3::new(b % per, b / (per * per), (b / per) % per) * BRICK_SIZE
}

/// World cell of a brick's cell `index` (x + 8(z + 8y)).
pub(super) fn cell_at(chunk: IVec3, brick: u8, index: usize) -> IVec3 {
    let i = index as i32;
    chunk * CHUNK_SIZE + brick_origin(brick) + IVec3::new(i % BRICK_SIZE, i / (BRICK_SIZE * BRICK_SIZE), (i / BRICK_SIZE) % BRICK_SIZE)
}

/// Index of a brick's cell in its chunk's block array.
pub(super) fn block_index(brick: u8, index: usize) -> usize {
    let p = brick_origin(brick) + IVec3::new((index % 8) as i32, (index / 64) as i32, ((index / 8) % 8) as i32);
    ((p.y * CHUNK_SIZE + p.z) * CHUNK_SIZE + p.x) as usize
}

/// Read one brick of the world as the kernel should see it. `live` is false in the ring's outer
/// shell, where powders are still legacy cells and so come in as walls. False when the chunk's
/// source is not ready; it has been requested and `out` is untouched.
pub(super) fn read_brick(
    world: &World,
    sources: &mut Residency,
    chunk: IVec3,
    brick: u8,
    live: bool,
    out: &mut [Cell; BRICK_CELLS],
) -> bool {
    let cfg = world.sample_config();
    let (floor, roof) = (cfg.min_world_y(), cfg.max_world_y());
    let base = chunk * CHUNK_SIZE + brick_origin(brick);
    let wall = Cell::filled(wall());
    // Outside the world's height nothing moves, and no source exists to ask for.
    if base.y + BRICK_SIZE <= floor || base.y >= roof {
        out.fill(wall);
        return true;
    }
    if !sources.request_for(world, chunk, chunk) {
        return false;
    }
    let Some(data) = sources.chunk_data(world, chunk) else { return false };
    let clipped = base.y < floor || base.y + BRICK_SIZE > roof;
    // A cell inside a machine refuses every write, so nothing may be sent into it.
    let guarded = !world.factory.nodes.is_empty();
    let table: &[u8] = &MATERIAL;
    let origin = brick_origin(brick);
    let mut index = 0;
    for y in 0..BRICK_SIZE {
        for z in 0..BRICK_SIZE {
            let row = (((origin.y + y) * CHUNK_SIZE + origin.z + z) * CHUNK_SIZE + origin.x) as usize;
            for x in 0..BRICK_SIZE {
                let block = data.blocks[row + x as usize];
                let mut material = table.get(block as usize).copied().unwrap_or(wall.material);
                if material != 0 && material != wall.material && !live {
                    material = wall.material;
                }
                if material == 0 && (clipped || guarded) {
                    let p = base + IVec3::new(x, y, z);
                    if p.y < floor || p.y >= roof || (guarded && !cellular::allowed(world, p)) {
                        material = wall.material;
                    }
                }
                out[index] = if material == 0 { Cell::EMPTY } else { Cell::filled(material) };
                index += 1;
            }
        }
    }
    true
}
