//! Rotating-drum crusher rig state: runs only with power, input, clear output
//! and an undamaged drum. Pure state machine; deterministic fixed steps.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RigState {
    Off,
    Idle,
    Blocked,
    Damaged,
    Running,
}

#[derive(Clone, Debug, Default)]
pub struct CrusherRig {
    /// Drum angle in 1/256 turns.
    pub angle: u8,
    pub damage: u16,
}

pub const DAMAGE_LIMIT: u16 = 100;
pub const TURN_PER_TICK: u8 = 4;

impl CrusherRig {
    pub fn tick(&mut self, rule_on: bool, has_input: bool, output_clear: bool, power: bool) -> RigState {
        if !rule_on {
            return RigState::Off;
        }
        if self.damage >= DAMAGE_LIMIT {
            return RigState::Damaged;
        }
        if !has_input || !power {
            return RigState::Idle;
        }
        if !output_clear {
            return RigState::Blocked;
        }
        self.angle = self.angle.wrapping_add(TURN_PER_TICK);
        RigState::Running
    }
}
