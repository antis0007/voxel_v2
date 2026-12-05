//! L149 diagonal stripe test for the second-phase conversion. Pure and seeded.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Decay,
    Bright,
}

fn mix(mut h: u64) -> u64 {
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^= h >> 33;
    h = h.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    h ^ (h >> 33)
}

/// Which state, if any, claims the metre column (x, z). Stripes run diagonally:
/// `((x + z + offset) mod period) < width`; parity of the band picks the state.
pub fn stripe_state(seed: u64, x: i32, z: i32, period: u16, width: u16) -> Option<State> {
    if period == 0 || width >= period {
        return None;
    }
    let p = i64::from(period);
    let offset = (mix(seed ^ 0x4c31_3439) % period as u64) as i64;
    let s = i64::from(x) + i64::from(z) + offset;
    if s.rem_euclid(p) >= i64::from(width) {
        return None;
    }
    Some(if s.div_euclid(p) & 1 == 0 { State::Decay } else { State::Bright })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_seed_same_stripes() {
        for x in -50..50 {
            assert_eq!(stripe_state(7, x, 3, 96, 24), stripe_state(7, x, 3, 96, 24));
        }
    }
}
