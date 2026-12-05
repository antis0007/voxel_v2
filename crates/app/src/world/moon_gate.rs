//! Crossing between the moon seen from space and its voxel realm.
//!
//! From space the moon is a mesh over a height function (`planet::ground_mesh`).
//! Touching down on it crosses into `RealmKind::Moon`, the same ground as
//! voxels; climbing `LEAVE_M` over that ground crosses back to the place in
//! space above it. No gate block: `hall_gate::Travel` is asked for the crossing
//! as soon as `crossing` reports one.
use super::{World, WorldType};
use crate::player::Player;
use engine_voxel::RealmKind;
use engine_worldgen::moonscape;
use glam::DVec3;

pub use super::lightless_gate::Shaft;

/// Height over the realm's ground at which a climbing body is handed back to space, metres.
pub const LEAVE_M: f32 = 240.0;

/// The star system's moon, when it is the body the realm was generated for.
fn moon() -> Option<engine_space::BodyId> {
    let system = crate::planet::influence::system()?;
    let body = system.id("moon")?;
    (body.0 == moonscape::BODY && (system.radius(body) - moonscape::RADIUS_M).abs() < 0.5).then_some(body)
}

/// Body-axes direction under a player standing on the moon in a planet world.
pub fn landing(w: &World, player: &Player) -> Option<DVec3> {
    if w.world_type != WorldType::Planet || w.sample_config().is_hell() || crate::planet::review::enabled() {
        return None;
    }
    let anchor = player.anchor?;
    (Some(anchor.body) == moon() && player.on_ground).then(|| anchor.pos.normalize_or(DVec3::Y))
}

/// Body-axes direction under a player who has climbed out of the moon realm.
pub fn leaving(w: &World, player: &Player) -> Option<DVec3> {
    if w.world_type.realm() != Some(RealmKind::Moon) {
        return None;
    }
    let scale = w.voxel_scale.meters();
    let feet = player.pos * scale;
    let (top, _) = moonscape::ground(w.seed, feet.x, feet.z);
    (feet.y > top + LEAVE_M).then(|| moonscape::dir_at(f64::from(feet.x), f64::from(feet.z)))
}

/// The crossing the player's place asks for, if any.
pub fn crossing(w: &World, player: &Player) -> Option<Shaft> {
    if w.adventure.health <= 0.0 {
        return None;
    }
    if landing(w, player).is_some() {
        Some(Shaft::Descend)
    } else if leaving(w, player).is_some() {
        Some(Shaft::Ascend)
    } else {
        None
    }
}

/// Frames to wait before asking again after a crossing was asked for: a refused
/// crossing must not ask every frame.
const RETRY_FRAMES: u32 = 600;

/// True once per `RETRY_FRAMES` while a crossing is due; call once a frame.
pub fn due(w: &World, player: &Player) -> bool {
    use std::sync::atomic::{AtomicU32, Ordering};
    static WAIT: AtomicU32 = AtomicU32::new(0);
    let wait = WAIT.load(Ordering::Relaxed);
    if wait > 0 {
        WAIT.store(wait - 1, Ordering::Relaxed);
        return false;
    }
    if crossing(w, player).is_none() {
        return false;
    }
    WAIT.store(RETRY_FRAMES, Ordering::Relaxed);
    true
}
