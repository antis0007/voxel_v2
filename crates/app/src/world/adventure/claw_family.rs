//! Optional per-species crab/leech behaviour families (rule `marine_families`).
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Family {
    Claw { reach: f32, tell_s: f32, recover_s: f32, armor_arc_deg: f32, armor_mult: f32 },
    Attach { reach: f32, attach_s: f32, max_s: f32, tick_s: f32, tick_dmg: f32, shake_needed: u8 },
}

fn mix(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^ (x >> 16)
}

/// 0 = left claw, 1 = right claw; seeded and deterministic.
pub fn pick_side(seed: u32, slot: u32, attacks: u32) -> u8 {
    (mix(seed ^ mix(slot) ^ attacks.wrapping_mul(0x9e37_79b9)) & 1) as u8
}

/// Damage multiplier: hits within the armored front arc are reduced.
/// `front` is the crab's facing, `hit_dir` the direction the hit travels (both unit).
pub fn armor_factor(front: [f32; 2], hit_dir: [f32; 2], family: &Family) -> f32 {
    let Family::Claw { armor_arc_deg, armor_mult, .. } = *family else { return 1.0 };
    let cos = -(front[0] * hit_dir[0] + front[1] * hit_dir[1]);
    if cos >= (armor_arc_deg * 0.5).to_radians().cos() { armor_mult } else { 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    const C: Family = Family::Claw { reach: 1.6, tell_s: 0.7, recover_s: 1.2, armor_arc_deg: 120.0, armor_mult: 0.35 };
    #[test]
    fn side_is_deterministic() {
        assert_eq!(pick_side(1, 2, 3), pick_side(1, 2, 3));
    }
    #[test]
    fn front_reduced_flank_full() {
        assert_eq!(armor_factor([0.0, 1.0], [0.0, -1.0], &C), 0.35);
        assert_eq!(armor_factor([0.0, 1.0], [1.0, 0.0], &C), 1.0);
    }
}
