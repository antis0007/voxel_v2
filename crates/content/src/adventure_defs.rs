//! Adventure leaf rules shared with the app crate.

/// Mastery tier for a number of cleared encounters.
pub fn mastery(clears: usize) -> u32 {
    if clears >= 7 {
        3
    } else if clears >= 3 {
        2
    } else if clears >= 1 {
        1
    } else {
        0
    }
}

/// Music phase (0..=2) from a boss health fraction.
pub fn boss_phase(frac: f32) -> u8 {
    if frac > 0.66 { 0 } else if frac > 0.33 { 1 } else { 2 }
}

use glam::{Quat, Vec3};

/// Drops the component of `v` along local up.
pub fn along_floor(up: Vec3, v: Vec3) -> Vec3 {
    if up.dot(Vec3::Y) > 0.999 {
        Vec3::new(v.x, 0.0, v.z)
    } else {
        v - up * v.dot(up)
    }
}

/// World-space heading for a yaw measured in the local up frame.
pub fn yaw_forward(up: Vec3, yaw: f32) -> Vec3 {
    let local = Vec3::new(-yaw.sin(), 0.0, -yaw.cos());
    if up.dot(Vec3::Y) > 0.999 {
        local
    } else {
        Quat::from_rotation_arc(Vec3::Y, up) * local
    }
}

/// Yaw in the local up frame that faces world direction `v`.
pub fn local_yaw(up: Vec3, v: Vec3) -> f32 {
    let flat = if up.dot(Vec3::Y) > 0.999 { v } else { Quat::from_rotation_arc(up, Vec3::Y) * v };
    (-flat.x).atan2(-flat.z)
}

pub fn rank_name(rank: u32) -> &'static str {
    match rank {
        0 => "Wayfarer",
        1 => "Delver",
        2 => "Runekeeper",
        _ => "Arcanist",
    }
}
