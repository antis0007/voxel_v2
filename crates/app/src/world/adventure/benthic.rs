//! Pure benthic ambush state machine: hidden, reveal, grip, retreat. Fixed steps only.
use engine_content::BenthicAmbushDef;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BenthicState {
    #[default]
    Hidden,
    Revealed,
    Gripping { ticks: u32, damage: u32 },
    Retreating { ticks: u32 },
    Cooldown { ticks: u32 },
}

/// Advance one tick. Returns the new state and player slow percent (0 unless gripped).
/// Grip releases on timeout, accumulated damage, or distance beyond reveal range.
pub fn step(def: &BenthicAmbushDef, s: BenthicState, dist_m: f32, damage_taken: f32) -> (BenthicState, u8) {
    use BenthicState::*;
    match s {
        Hidden if dist_m <= def.reveal_range_m => (Revealed, 0),
        Hidden => (Hidden, 0),
        Revealed if dist_m > def.reveal_range_m => (Hidden, 0),
        Revealed if dist_m <= def.strike_range_m => (Gripping { ticks: 0, damage: 0 }, slow(def)),
        Revealed => (Revealed, 0),
        Gripping { ticks, damage } => {
            let damage = damage.saturating_add(damage_taken.max(0.0) as u32);
            let ticks = ticks + 1;
            if damage as f32 >= def.break_damage || ticks >= def.arm_hold_ticks || dist_m > def.reveal_range_m {
                (Retreating { ticks: 0 }, 0)
            } else {
                (Gripping { ticks, damage }, slow(def))
            }
        }
        Retreating { ticks } if ticks + 1 >= def.retreat_ticks => (Cooldown { ticks: 0 }, 0),
        Retreating { ticks } => (Retreating { ticks: ticks + 1 }, 0),
        Cooldown { ticks } if ticks + 1 >= def.cooldown_ticks => (Hidden, 0),
        Cooldown { ticks } => (Cooldown { ticks: ticks + 1 }, 0),
    }
}

fn slow(def: &BenthicAmbushDef) -> u8 {
    (def.arms as u32 * 15).min(80) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    fn def() -> BenthicAmbushDef {
        engine_content::benthic_ambush().remove(0)
    }
    #[test]
    fn grip_breaks_on_damage() {
        let d = def();
        let (s, slow) = step(&d, BenthicState::Revealed, 1.0, 0.0);
        assert!(slow > 0);
        let (s, _) = step(&d, s, 1.0, 10.0);
        assert!(matches!(s, BenthicState::Retreating { .. }));
    }
    #[test]
    fn far_stays_hidden() {
        assert_eq!(step(&def(), BenthicState::Hidden, 50.0, 0.0).0, BenthicState::Hidden);
    }
}
