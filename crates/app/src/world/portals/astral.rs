//! Procedural openings from the world seed. Their IDs and positions follow
//! the dungeon cell and never need a sidecar or a terrain edit.
use super::{Frame, Portal, gates};
use crate::world::{World, dungeon};
use glam::{DQuat, DVec2, Vec3};

const NAMESPACE: u64 = 0xe000_0000_0000_0000;

pub fn pair(world: &World, near_m: Vec3) -> Option<[Portal; 2]> {
    let link = dungeon::astral_link_near(&world.sample_config(), near_m)?;
    let half_size = DVec2::new(f64::from(dungeon::ASTRAL_GATE_HALF_WIDTH), f64::from(dungeon::ASTRAL_GATE_HALF_HEIGHT));
    let frame = |center: Vec3, normal: Vec3| Frame {
        center: center.as_dvec3(),
        rotation: DQuat::from_rotation_y(f64::from(normal.x).atan2(f64::from(normal.z))),
        half_size,
    };
    let (x, z) = link.cell;
    let key = |coordinate: i32| u64::from(coordinate as u32 & 0x00ff_ffff);
    let id = NAMESPACE | (key(x) << 25) | (key(z) << 1);
    let portal = Portal {
        id,
        source: gates::realm(),
        destination: gates::realm(),
        entrance: frame(link.approach, -link.inward),
        exit: frame(link.chamber, link.inward),
    };
    let back = portal.reverse(id + 1);
    Some([portal, back])
}

/// The portal camera inherits the primary view's lighting uniform. Supply the
/// destination's chamber state independently of where the player is standing.
pub fn view_mood(id: u64) -> f32 {
    if id >> 60 != NAMESPACE >> 60 { return 0.0; }
    if id & 1 == 0 { 1.0 } else { -1.0 }
}

/// At an active opening, use the precise eye so the view through the window
/// and the view just after crossing resolve to the same chamber lighting.
pub fn chamber_mood(world: &World, eye_m: Vec3) -> Option<f32> {
    let cfg = world.sample_config();
    dungeon::astral_link_near(&cfg, eye_m)?;
    Some(dungeon::cosmos_at(&cfg, eye_m))
}
