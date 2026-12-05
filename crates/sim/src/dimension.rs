//! Dimension lifecycle (owner W08): which gated dimensions a world has opened.
//! Pure state stepped from an event list; no clock and no random choice.
use std::collections::{BTreeMap, BTreeSet};

/// One gated dimension row as the tick sees it: defeating `boss` sets `flag`,
/// and a set flag opens dimension `id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DimensionGate<'a> {
    pub id: &'a str,
    pub boss: &'a str,
    pub flag: &'a str,
    /// Flag that must already be set before a defeat counts; empty for none.
    pub requires: &'a str,
}

/// Sorted containers keep iteration and any later encoding order stable.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DimensionState {
    pub open: BTreeSet<String>,
    pub flags: BTreeSet<String>,
    /// Defeats recorded per boss id, saturating.
    pub phase: BTreeMap<String, u8>,
}

/// One step: record each defeated boss and set its flags, then open every
/// gate whose flag is set, in table order. A chained gate (`requires`) counts
/// a defeat only when its required flag was set before that defeat, so one
/// defeat advances a chain by one link.
pub fn dimension_tick(state: &mut DimensionState, defeated: &[String], gates: &[DimensionGate]) {
    for boss in defeated {
        let phase = state.phase.entry(boss.clone()).or_insert(0);
        *phase = phase.saturating_add(1);
        let earned: Vec<&str> = gates
            .iter()
            .filter(|g| g.boss == boss && (g.requires.is_empty() || state.flags.contains(g.requires)))
            .map(|g| g.flag)
            .collect();
        for flag in earned {
            state.flags.insert(flag.to_owned());
        }
    }
    for gate in gates {
        if state.flags.contains(gate.flag) {
            state.open.insert(gate.id.to_owned());
        }
    }
}

/// True when `id` has no gate or its gate has opened.
pub fn can_enter(state: &DimensionState, id: &str, gates: &[DimensionGate]) -> bool {
    state.open.contains(id) || !gates.iter().any(|g| g.id == id)
}
