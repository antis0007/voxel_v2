//! Strength-based signal line: strength falls by one per wire block (15 max),
//! a repeater restores full strength after a 1..=4 tick delay, passes one way
//! only, and holds its output while locked. Fixed steps, no wall clock.

pub const MAX_STRENGTH: u8 = 15;
pub const MIN_DELAY: u8 = 1;
pub const MAX_DELAY: u8 = 4;

/// Strength after `hops` wire blocks from a source of `strength`.
pub fn decay(strength: u8, hops: u32) -> u8 {
    let s = strength.min(MAX_STRENGTH) as u32;
    s.saturating_sub(hops) as u8
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Repeater {
    /// Delay in ticks, clamped to 1..=4.
    pub delay: u8,
    pub locked: bool,
    pub output: bool,
    /// Pending level and ticks left before it is applied.
    pending: Option<(bool, u8)>,
}

impl Repeater {
    pub fn new(delay: u8) -> Self {
        Self {
            delay: delay.clamp(MIN_DELAY, MAX_DELAY),
            locked: false,
            output: false,
            pending: None,
        }
    }

    /// Advance one tick. `input` is the strength on the back face only;
    /// the output never feeds back. Returns the output strength.
    pub fn step(&mut self, input: u8) -> u8 {
        if !self.locked {
            let want = input > 0;
            match self.pending {
                Some((level, _)) if level == want => {}
                None if want == self.output => {}
                _ => self.pending = Some((want, self.delay)),
            }
        }
        if !self.locked {
            if let Some((level, left)) = self.pending {
                if left <= 1 {
                    self.output = level;
                    self.pending = None;
                } else {
                    self.pending = Some((level, left - 1));
                }
            }
        }
        if self.output {
            MAX_STRENGTH
        } else {
            0
        }
    }
}
