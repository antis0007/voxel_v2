//! Seeded d20-style checks from `assets/attributes.ron`. Pure: no clock, no RNG state.
use std::sync::LazyLock;

const RON: &str = include_str!("../../../../../assets/attributes.ron");

#[derive(Clone, Debug, serde::Deserialize)]
pub struct Attribute {
    pub id: String,
    pub label: String,
    pub base: i32,
    pub per_level_x10: i32,
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct Class {
    pub id: String,
    pub label: String,
    pub bonus: Vec<(String, i32)>,
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct Check {
    pub id: String,
    pub attribute: String,
    pub die: u32,
    pub base_dc: i32,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Table {
    pub attributes: Vec<Attribute>,
    pub classes: Vec<Class>,
    pub checks: Vec<Check>,
}

pub static TABLE: LazyLock<Table> = LazyLock::new(|| {
    ron::from_str(RON).unwrap_or_else(|error| {
        eprintln!("[progression] assets/attributes.ron: {error}");
        Table::default()
    })
});

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Roll {
    // fields below are plain data
    pub die: u8,
    pub roll: u8,
    pub bonus: i16,
    pub dc: i16,
    pub margin: i16,
    pub success: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Ctx {
    pub world_seed: u64,
    pub actor: u32,
    pub tick: u64,
    pub site: u32,
}

fn splitmix64(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// 1..=die, fixed by the context alone.
pub fn roll(ctx: Ctx, die: u32) -> u32 {
    let die = die.clamp(1, 255) as u64;
    let h = ctx.world_seed
        ^ (u64::from(ctx.actor) << 32)
        ^ ctx.tick.wrapping_mul(0xD6E8_FEB8_6659_FD93)
        ^ u64::from(ctx.site).wrapping_mul(0xA076_1D64_78BD_642F);
    1 + (splitmix64(h) % die) as u32
}

/// Attribute bonus from level; the first class row is the default class.
pub fn bonus(state: &super::State, table: &Table, attr: &str) -> i32 {
    let Some(a) = table.attributes.iter().find(|a| a.id == attr) else {
        return 0;
    };
    let level = super::xp::level_of(state.xp).0 as i32;
    let class = table
        .classes
        .first()
        .and_then(|c| c.bonus.iter().find(|(id, _)| id == attr))
        .map_or(0, |(_, b)| *b);
    a.base + level.saturating_mul(a.per_level_x10) / 10 + class
}

pub fn resolve(table: &Table, state: &super::State, check_id: &str, ctx: Ctx) -> Option<Roll> {
    let c = table.checks.iter().find(|c| c.id == check_id)?;
    let die = c.die.clamp(1, 255);
    let r = roll(ctx, die);
    let b = bonus(state, table, &c.attribute);
    let margin = r as i32 + b - c.base_dc;
    let success = if r == 1 && die > 1 {
        false
    } else if r == die {
        true
    } else {
        margin >= 0
    };
    Some(Roll {
        die: die as u8,
        roll: r as u8,
        bonus: b.clamp(-32768, 32767) as i16,
        dc: c.base_dc.clamp(-32768, 32767) as i16,
        margin: margin.clamp(-32768, 32767) as i16,
        success,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(tick: u64) -> Ctx {
        Ctx { world_seed: 42, actor: 1, tick, site: 7 }
    }

    #[test]
    fn checks_are_seeded_and_valid() {
        let t = &*TABLE;
        assert!(!t.checks.is_empty());
        let s = super::super::State::default();
        let id = &t.checks[0].id;
        assert_eq!(resolve(t, &s, id, ctx(3)), resolve(t, &s, id, ctx(3)));
        let mut seen = std::collections::BTreeSet::new();
        for tick in 0..16 {
            let r = resolve(t, &s, id, ctx(tick)).unwrap();
            assert!(r.roll >= 1 && r.roll <= r.die);
            seen.insert(r.roll);
        }
        assert!(seen.len() >= 2);
        for c in &t.checks {
            assert!(t.attributes.iter().any(|a| a.id == c.attribute));
        }
        for c in &t.classes {
            assert!(c.bonus.iter().all(|(id, _)| t.attributes.iter().any(|a| a.id == *id)));
        }
    }
}
