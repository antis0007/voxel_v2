//! What the soles feel: the face ahead, a ceiling above, metal underfoot.
use super::Grip;
use crate::player::{Input, Player};
use crate::world::{World, player_height_blocks, player_width_blocks};
use glam::{DVec3, IVec3, Vec3};

/// The body's feet in world cells.
fn feet(p: &Player) -> DVec3 {
    p.mag.origin.as_dvec3() + p.pos.as_dvec3()
}

fn metal(world: &World, at: DVec3, g: &Grip) -> bool {
    let cell = at.floor().as_ivec3();
    world.solid(cell) && world.get(cell).material().sim.electric_conductivity >= g.min_conductivity
}

/// The world axis a tangent direction mostly points along.
fn axis_of(v: Vec3) -> Option<IVec3> {
    let a = v.abs();
    let i = if a.x >= a.y && a.x >= a.z {
        0
    } else if a.y >= a.z {
        1
    } else {
        2
    };
    (a[i] >= 0.8).then(|| {
        let mut n = IVec3::ZERO;
        n[i] = v[i].signum() as i32;
        n
    })
}

/// A solid face the held direction runs square into at mid-body: its normal,
/// and whether its block is metal.
pub(super) fn face_ahead(p: &Player, input: &Input, world: &World, g: &Grip) -> Option<(IVec3, bool)> {
    let held = |a: bool, b: bool| (i32::from(a) - i32::from(b)) as f32;
    let wish = p.flat_forward() * held(input.forward, input.back)
        + p.right_dir() * held(input.right, input.left);
    let dir = axis_of(wish.try_normalize()?)?;
    let up = p.up_dir();
    if dir.as_vec3().dot(up).abs() > 0.1 {
        return None;
    }
    let m = world.voxel_scale.meters();
    let radius = player_width_blocks(world.voxel_scale, p.scale) * 0.5;
    let half = player_height_blocks(world.voxel_scale, p.scale) * 0.5;
    let at = feet(p) + (up * half + dir.as_vec3() * (radius + g.reach / m)).as_dvec3();
    world.solid(at.floor().as_ivec3()).then(|| (-dir, metal(world, at, g)))
}

/// A metal ceiling just above the head of an airborne body with Jump held.
pub(super) fn ceiling_above(p: &Player, input: &Input, world: &World, g: &Grip) -> Option<IVec3> {
    if !g.ceilings || !input.jump || p.on_ground {
        return None;
    }
    let m = world.voxel_scale.meters();
    let height = player_height_blocks(world.voxel_scale, p.scale);
    let at = feet(p) + (Vec3::Y * (height + g.reach / m)).as_dvec3();
    metal(world, at, g).then_some(IVec3::NEG_Y)
}

/// Metal within a short reach under the soles, at the centre or any edge.
pub(super) fn underfoot(p: &Player, world: &World, g: &Grip) -> bool {
    let m = world.voxel_scale.meters();
    let rim = player_width_blocks(world.voxel_scale, p.scale) * 0.35;
    let (ahead, side) = (p.flat_forward(), p.right_dir());
    let base = feet(p) - (p.up_dir() * (0.15 / m)).as_dvec3();
    [Vec3::ZERO, ahead * rim, -ahead * rim, side * rim, -side * rim]
        .into_iter()
        .any(|offset| metal(world, base + offset.as_dvec3(), g))
}
