//! Narrows `R_fine` when the fine pass is cut short and widens it again after quiet ticks.
use crate::{FineRegion, FineStepStats};
use glam::IVec3;

/// Fine radii in metres, widest first: the governor steps down this list before any block radius.
pub const FINE_RADII: [u32; 3] = [24, 16, 12];
/// Ticks without a cut before the radius widens one level: two seconds at 60 Hz.
pub const RECOVER_TICKS: u32 = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FineGovernor {
    level: u8,
    quiet: u32,
    streak: u32,
    narrow_after: u32,
}

impl Default for FineGovernor {
    fn default() -> Self {
        Self { level: 0, quiet: 0, streak: 0, narrow_after: 1 }
    }
}

impl FineGovernor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Narrow only after `n` consecutive cut ticks (clamped 1..=8); 1 is the original behaviour.
    pub fn with_narrow_after(n: u32) -> Self {
        Self { narrow_after: n.clamp(1, 8), ..Self::default() }
    }

    pub fn level(&self) -> u8 {
        self.level
    }

    pub fn radius(&self) -> u32 {
        FINE_RADII[self.level as usize]
    }

    pub fn region(&self, center: IVec3) -> FineRegion {
        FineRegion { center, radius: self.radius() }
    }

    /// A cut or an overflowed awake cap narrows at once; `RECOVER_TICKS` quiet ticks widen one level.
    pub fn observe(&mut self, fine: &FineStepStats) {
        if fine.truncated || fine.deferred > 0 {
            self.streak += 1;
            self.quiet = 0;
            if self.streak >= self.narrow_after {
                self.level = (self.level + 1).min(FINE_RADII.len() as u8 - 1);
                self.streak = 0;
            }
        } else {
            self.streak = 0;
        }
        if !(fine.truncated || fine.deferred > 0) && self.level > 0 {
            self.quiet += 1;
            if self.quiet >= RECOVER_TICKS {
                self.level -= 1;
                self.quiet = 0;
            }
        }
    }
}
