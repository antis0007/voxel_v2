//! Charged swing of heavy tools: hold to build force, release to crack a crater.
use crate::world::BlockId;
use glam::IVec3;

/// Seconds of holding for a full charge.
pub const FULL_S: f32 = 0.85;
/// Smallest charge that still lands as a swing; a tap does nothing.
pub const MIN_FRACTION: f32 = 0.25;
/// Crater radius in metres at the smallest and the full charge.
const RADIUS_M: (f32, f32) = (0.9, 2.6);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Charge {
    held_for: f32,
    target: Option<(IVec3, BlockId)>,
}

impl Charge {
    /// Aim changes cancel stored force instead of releasing it on another block.
    pub fn track(&mut self, target: (IVec3, BlockId), held: bool, dt: f32) -> Option<f32> {
        if self.target != Some(target) {
            *self = Self::default();
            if !held { return None; }
            self.target = Some(target);
        }
        self.tick(held, dt)
    }

    /// Builds charge while `held`; returns the fraction when the button is released.
    pub fn tick(&mut self, held: bool, dt: f32) -> Option<f32> {
        if held {
            self.held_for = (self.held_for + dt.max(0.0)).min(FULL_S);
            return None;
        }
        let fraction = self.fraction();
        self.held_for = 0.0;
        (fraction >= MIN_FRACTION).then_some(fraction)
    }

    pub fn fraction(&self) -> f32 {
        self.held_for / FULL_S
    }

    /// Charge for the HUD ring while building, hidden at zero.
    pub fn display(&self) -> Option<f32> {
        (self.held_for > 0.0).then(|| self.fraction())
    }
}

/// Crater radius in metres for a released charge.
pub fn radius_m(fraction: f32) -> f32 {
    let t = ((fraction - MIN_FRACTION) / (1.0 - MIN_FRACTION)).clamp(0.0, 1.0);
    RADIUS_M.0 + (RADIUS_M.1 - RADIUS_M.0) * t
}

#[derive(serde::Deserialize)]
struct CannonTable {
    shot_mass: u32,
    max_barrel_len: u32,
    max_charge: u32,
    range_per_charge: u32,
    range_per_barrel: u32,
    recoil_per_charge: u32,
}

static CANNONS: std::sync::LazyLock<Option<CannonTable>> =
    std::sync::LazyLock::new(|| ron::from_str(include_str!("../../../../../assets/cannons.ron")).ok());

/// Result of one cannon shot: range in voxels, recoil in milli-units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CannonShot {
    pub range_voxels: u32,
    pub recoil_milli: u32,
}

/// Range and recoil from the built barrel (voxels past the breech) and charge.
/// None without a breech, an empty barrel, zero charge, or missing data.
/// Barrel length: contiguous built blocks from `start` along the dominant axis of `dir`.
pub fn barrel_len(world: &crate::world::World, start: IVec3, dir: glam::Vec3, max: u32) -> u32 {
    let a = dir.abs();
    let axis = if a.x >= a.y && a.x >= a.z { IVec3::X * dir.x.signum() as i32 } else if a.y >= a.z { IVec3::Y * dir.y.signum() as i32 } else { IVec3::Z * dir.z.signum() as i32 };
    let mut n = 0;
    while n < max && world.get(start + axis * n as i32) != BlockId::Air {
        n += 1;
    }
    n
}

pub fn cannon_shot(has_breech: bool, barrel_len: u32, charge: u32) -> Option<CannonShot> {
    let t = CANNONS.as_ref()?;
    if !has_breech || barrel_len == 0 || charge == 0 || t.shot_mass == 0 {
        return None;
    }
    let (b, c) = (barrel_len.min(t.max_barrel_len), charge.min(t.max_charge));
    Some(CannonShot {
        range_voxels: c * t.range_per_charge + b * t.range_per_barrel,
        recoil_milli: c * t.recoil_per_charge * 1000 / t.shot_mass,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_releases_nothing() {
        let mut c = Charge::default();
        assert_eq!(c.tick(true, 0.1), None);
        assert_eq!(c.tick(false, 0.0), None);
        assert_eq!(c.display(), None);
    }

    #[test]
    fn release_reports_fraction_and_resets() {
        let mut c = Charge::default();
        c.tick(true, FULL_S * 0.5);
        assert_eq!(c.tick(false, 0.0), Some(0.5));
        assert_eq!(c.tick(false, 0.0), None);
    }

    #[test]
    fn charge_caps_at_full() {
        let mut c = Charge::default();
        c.tick(true, 10.0);
        assert_eq!(c.tick(false, 0.0), Some(1.0));
    }

    #[test]
    fn radius_grows_with_charge() {
        assert!(radius_m(MIN_FRACTION) < radius_m(0.6));
        assert!(radius_m(0.6) < radius_m(1.0));
        assert_eq!(radius_m(1.0), 2.6);
    }
}
