//! Spell discovery. A wand tier decides which spells it *can* hold; the spell
//! log decides which ones the player has actually *found*. Fresh adventures
//! start with a small starter set and earn the rest from guardians, cleared
//! sites and wand upgrades. Everything else (old saves, tests, creative
//! scenes) defaults to "everything found", so nothing a player already owned
//! is ever taken away.
use super::*;

/// The spells seeded into a tier-1 wand.
pub const STARTER_SPELLS: [u32; 4] = [0, 1, 2, 4];

const WORDS: usize = 4;
pub(super) const LAST_SPELL_BIT: u32 = WORDS as u32 * 32 - 1;

/// Spell knowledge. The fourth word was added in save version 56.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
pub struct SpellLog {
    bits: [u32; 3],
    #[cfg_attr(feature = "multiplayer", serde(default))]
    extra: u32,
}

impl SpellLog {
    /// Every spell found. This is the default so legacy state is never reduced.
    pub const fn all() -> Self {
        Self {
            bits: [!0; 3],
            extra: !0,
        }
    }

    pub fn starter() -> Self {
        let mut log = Self { bits: [0; 3], extra: 0 };
        for id in STARTER_SPELLS {
            log.add(id);
        }
        log
    }

    pub fn has(&self, id: u32) -> bool {
        id <= MAX_SPELL_ID && self.words()[(id / 32) as usize] & (1 << (id % 32)) != 0
    }

    /// Marks a spell found; true if it was new.
    pub fn add(&mut self, id: u32) -> bool {
        if id > MAX_SPELL_ID || self.has(id) {
            return false;
        }
        if id < 96 {
            self.bits[(id / 32) as usize] |= 1 << (id % 32);
        } else {
            self.extra |= 1 << (id % 32);
        }
        true
    }

    /// Spells 6 and 7 are discovered by claiming reliquaries, which already
    /// gate them through the rare-magic bits, so the log never blocks them.
    pub fn grants(&self, id: u32) -> bool {
        matches!(id, 6 | 7) || self.has(id)
    }

    pub fn words(&self) -> [u32; WORDS] {
        [self.bits[0], self.bits[1], self.bits[2], self.extra]
    }

    pub fn from_words(bits: [u32; WORDS]) -> Self {
        let [a, b, c, extra] = bits;
        Self { bits: [a, b, c], extra }
    }
}

impl Default for SpellLog {
    fn default() -> Self {
        Self::all()
    }
}

/// The lowest wand tier that can hold this spell with no rare-magic progress.
pub fn spell_tier(id: u32) -> u32 {
    (1..=3)
        .find(|&wand| spell_available(id, wand, 0))
        .unwrap_or(3)
}

/// True for ids that name a real spell and are found by the log (not by the
/// rare-magic reliquary path).
fn discoverable(id: u32) -> bool {
    id != wands::EMPTY && !matches!(id, 6 | 7 | spells::STORM_SURGE) && spell_name(id) != "Unknown spell"
}

pub(super) fn mix32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^ (x >> 16)
}

#[derive(serde::Deserialize)]
struct TierRow {
    menace: u8,
    bonus: u32,
}

/// Extra drop chance (percentage points) from assets/world_tiers.ron.
fn tier_bonus(menace: u8) -> u32 {
    static ROWS: std::sync::OnceLock<Vec<TierRow>> = std::sync::OnceLock::new();
    let rows = ROWS.get_or_init(|| {
        ron::from_str(include_str!("../../../../../assets/world_tiers.ron")).unwrap_or_default()
    });
    rows.iter().find(|r| r.menace == menace).map_or(0, |r| r.bonus)
}

/// Deterministic drop roll for a guardian's first defeat. The same enemy at the
/// same site always rolls the same number, so reloading cannot reroll loot.
/// Returns the salt to pick a spell with when the roll succeeds.
pub fn drop_roll(site: IVec3, slot: u32, menace: u8) -> Option<u32> {
    let h = mix32(
        (site.x as u32).wrapping_mul(0x9e37_79b1)
            ^ (site.y as u32).wrapping_mul(0x85eb_ca6b)
            ^ (site.z as u32).wrapping_mul(0xc2b2_ae35)
            ^ slot.wrapping_mul(0x27d4_eb2f)
            ^ 0xd15c_0000,
    );
    let chance = 65 + 10 * u32::from(menace.min(3)) + tier_bonus(menace.min(3));
    (h % 100 < chance).then_some(mix32(h ^ 0x51ed_270b))
}

/// Stable salt for the spell a cleared site teaches.
pub fn site_salt(site: IVec3) -> u32 {
    mix32(
        (site.x as u32).wrapping_mul(0x9e37_79b1)
            ^ (site.y as u32).wrapping_mul(0x85eb_ca6b)
            ^ (site.z as u32).wrapping_mul(0xc2b2_ae35)
            ^ 0x5a17_0000,
    )
}

/// Chaotic chassis: reorders the occupied slots (within the wand's capacity)
/// by a seeded Fisher-Yates pass. Empty slots stay where they are, so only the
/// order of the spells changes, never which spells are on the wand.
pub fn shuffle_deck(deck: &mut wands::Loadout, seed: u32, capacity: usize) {
    let spots: Vec<usize> = (0..wands::MAX_SLOTS.min(capacity))
        .filter(|&i| deck.slot(i) != wands::EMPTY)
        .collect();
    let mut spells: Vec<u32> = spots.iter().map(|&i| deck.slot(i)).collect();
    for i in (1..spells.len()).rev() {
        let j = mix32(seed ^ (i as u32).wrapping_mul(0x9e37_79b1)) as usize % (i + 1);
        spells.swap(i, j);
    }
    for (&spot, spell) in spots.iter().zip(spells) {
        deck.set_slot(spot, spell);
    }
}

impl Adventure {
    /// Begins a fresh adventure with only the starter spells found.
    pub fn begin_journey(&mut self) {
        self.spell_log = SpellLog::starter();
    }

    pub(super) fn effective_spell_log(&self) -> SpellLog {
        let mut log = self.spell_log;
        // Every adventurer can inscribe a basic return circle, including existing saves.
        log.add(super::fieldcraft::RECALL);
        use crate::world::progression::study;
        study::grant_spells(&mut log, self.study_lessons);
        let id = spells::STORM_SURGE;
        let mut bits = log.words();
        let word = &mut bits[(id / 32) as usize];
        let bit = 1 << (id % 32);
        if self.study_lessons & study::CONDUCTION_OBSERVED != 0 {
            *word |= bit;
        } else {
            *word &= !bit;
        }
        SpellLog::from_words(bits)
    }

    /// Can this spell be placed and cast right now: right wand tier (and rare
    /// progress where required) *and* found.
    pub fn can_wield(&self, spell: u32) -> bool {
        self.can_wield_at(spell, self.wand, self.loadout.mode)
    }

    pub(crate) fn can_wield_at(&self, spell: u32, tier: u32, mode: u32) -> bool {
        wands::fits_instrument(spell, mode)
            && spell_available(spell, tier, self.available_rare_spells())
            && (self.creative || self.effective_spell_log().grants(spell))
    }

    /// Creative access is temporary; earned rare-magic progress stays intact.
    pub(super) fn available_rare_spells(&self) -> u32 {
        if self.creative { u32::MAX } else { self.rare_spells }
    }

    /// The deck with every unfound spell blanked out, for evaluation. Slot
    /// positions are preserved so the evaluator's slot indices still match.
    pub(super) fn usable_loadout(&self) -> wands::Loadout {
        let mut deck = self.loadout;
        let log = self.effective_spell_log();
        for idx in 0..wands::MAX_SLOTS {
            let s = deck.slot(idx);
            if !wands::fits_instrument(s, deck.mode) || (s != wands::EMPTY && !self.creative && !log.grants(s)) {
                deck.set_slot(idx, wands::EMPTY);
            }
        }
        if !wands::is_grimoire(deck.mode)
            && (deck.mode == 3 || super::wand_items::shuffled(deck.seed, self.wand))
        {
            shuffle_deck(&mut deck, self.shuffle_seed, wands::capacity(self.wand));
        }
        deck
    }

    /// Undiscovered spells that could plausibly be found now: any tier up to one
    /// above the current wand, so a good drop can pull the player forward.
    pub fn discovery_pool(&self) -> Vec<u32> {
        let reach = self.wand.max(1) + 1;
        let log = self.effective_spell_log();
        (0..=MAX_SPELL_ID)
            .filter(|&id| {
                discoverable(id) && !log.has(id)
                    && (spell_tier(id) <= reach || spell_available(id, self.wand.max(1), self.rare_spells))
            })
            .collect()
    }

    /// Undiscovered spells this wand tier and instrument can already hold.
    fn current_tier_pool(&self) -> Vec<u32> {
        let tier = self.wand.max(1);
        self.discovery_pool()
            .into_iter()
            .filter(|&id| spell_available(id, tier, self.rare_spells)
                && wands::fits_instrument(id, self.loadout.mode))
            .collect()
    }

    /// Finds a usable spell first; future tiers only after that pool is exhausted.
    pub fn discover_with(&mut self, salt: u32) -> Option<u32> {
        let mut usable = self.current_tier_pool();
        let known = self.effective_spell_log();
        // The first discovery opens deck composition, not just another base spell.
        // Existing knowledge remains authoritative; no separate tutorial state.
        if !(0..=MAX_SPELL_ID).any(|id| known.grants(id) && wands::is_modifier(id)) {
            let modifiers: Vec<u32> = usable.iter().copied()
                .filter(|&id| wands::is_modifier(id))
                .collect();
            if !modifiers.is_empty() {
                usable = modifiers;
            }
        }
        let ahead: Vec<u32> = self
            .discovery_pool()
            .into_iter()
            .filter(|id| !usable.contains(id))
            .collect();
        let peek = usable.is_empty();
        let pool = if peek { &ahead } else { &usable };
        if pool.is_empty() {
            return None;
        }
        let id = pool[mix32(salt) as usize % pool.len()];
        self.spell_log.add(id);
        Some(id)
    }

    /// The guardian already passed its drop roll; never roll away the reward.
    pub fn discover_drop(&mut self, salt: u32) -> Option<u32> {
        self.discover_with(salt)
    }

    /// Finds a spell and tells the player about it.
    pub(super) fn discover_spell(
        &mut self,
        world: &mut World,
        salt: u32,
        at: Vec3,
        guaranteed: bool,
    ) {
        let found = if guaranteed {
            self.discover_with(salt)
        } else {
            self.discover_drop(salt)
        };
        let Some(id) = found else {
            return;
        };
        world.expedition.say(format!("Discovered · {}", spell_name(id)));
        sound(&mut self.sounds, Cue::Treasure, Some(at), 0.8);
        self.effect(at, spell_color(id), 1.1);
        self.spawn_voxel_burst(at, spell_color(id), 16, 2.4, 0.04);
    }

    /// A wand upgrade teaches four spells for immediate deck experimentation.
    /// Returns what was found, for the caller to announce.
    pub fn grant_upgrade_spells(&mut self, tier: u32) -> Vec<u32> {
        let base = 0x7a11_0000 ^ tier.wrapping_mul(0x9e37_79b1);
        (0..4u32)
            .filter_map(|n| self.discover_with(base ^ n.wrapping_mul(0x85eb_ca6b)))
            .collect()
    }

    pub fn encode_spell_log(&self, bytes: &mut Vec<u8>, extended: bool) {
        for word in self.spell_log.words().into_iter().take(if extended { WORDS } else { 3 }) {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
    }

    pub fn decode_spell_log(
        read: &mut impl FnMut() -> anyhow::Result<u32>,
        extended: bool,
    ) -> anyhow::Result<SpellLog> {
        Ok(SpellLog::from_words([read()?, read()?, read()?, if extended { read()? } else { 0 }]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{fluid::VoxelScalePreset, world::WorldType};

    #[test]
    fn default_log_keeps_everything_and_starter_is_small() {
        let all = SpellLog::default();
        assert!((0..=MAX_SPELL_ID).all(|id| all.has(id)));
        let start = SpellLog::starter();
        for id in STARTER_SPELLS {
            assert!(start.has(id));
        }
        assert_eq!((0..=MAX_SPELL_ID).filter(|&id| start.has(id)).count(), 4);
        assert!(!start.has(3) && !start.has(29) && !start.has(70));
        assert!(!start.has(MAX_SPELL_ID + 1), "out of range is never found");
    }

    #[test]
    fn add_reports_whether_a_spell_was_new() {
        let mut log = SpellLog::starter();
        assert!(log.add(3));
        assert!(!log.add(3));
        assert!(!log.add(0));
        assert!(!log.add(MAX_SPELL_ID + 1));
    }

    #[test]
    fn starter_spells_are_castable_on_the_first_wand() {
        for id in STARTER_SPELLS {
            assert!(spell_available(id, 1, 0), "starter spell {id} needs a better wand");
        }
    }

    #[test]
    fn rare_reliquary_spells_are_never_blocked_by_the_log() {
        let log = SpellLog::starter();
        assert!(log.grants(6) && log.grants(7));
        assert!(!log.grants(3));
        let mut a = Adventure::default();
        a.wand = 3;
        a.begin_journey();
        assert!(!a.can_wield(6), "rare gating still applies");
        a.rare_spells = (1 << 6) | (1 << 7);
        assert!(a.can_wield(6) && a.can_wield(7));
    }

    #[test]
    fn the_pool_excludes_found_rare_and_overly_advanced_spells() {
        let mut a = Adventure::default();
        a.wand = 1;
        a.begin_journey();
        let pool = a.discovery_pool();
        assert!(!pool.is_empty());
        assert!(pool.iter().all(|&id| !a.spell_log.has(id)));
        assert!(!pool.contains(&6) && !pool.contains(&7));
        assert!(!pool.contains(&8) && !pool.contains(&33));
        assert!(
            pool.iter().all(|&id| spell_tier(id) <= 2),
            "a tier-1 wand may only be offered tiers 1 and 2"
        );
        assert!(!pool.contains(&29), "meteor needs the top wand");
        a.wand = 3;
        assert!(a.discovery_pool().contains(&29));
    }

    #[test]
    fn discovery_is_deterministic_never_repeats_and_terminates() {
        let mut a = Adventure::default();
        a.wand = 3;
        a.begin_journey();
        let mut b = Adventure::default();
        b.wand = 3;
        b.begin_journey();
        let mut seen = std::collections::HashSet::new();
        let mut n = 0u32;
        while let Some(id) = a.discover_with(n) {
            assert!(seen.insert(id), "spell {id} found twice");
            assert_eq!(b.discover_with(n), Some(id), "same salt, same spell");
            n += 1;
            assert!(n < 200, "discovery never terminates");
        }
        // Everything reachable was found, and only the rare pair is held back.
        let expected = (0..=MAX_SPELL_ID).filter(|&id| discoverable(id)).count() - STARTER_SPELLS.len();
        assert_eq!(seen.len(), expected);
        assert!(!a.spell_log.has(6) && !a.spell_log.has(7));
    }

    #[test]
    fn drop_rolls_are_stable_and_in_a_sane_range() {
        let site = IVec3::new(120, 3, -44);
        assert_eq!(drop_roll(site, 2, 1), drop_roll(site, 2, 1));
        for menace in 0..=3u8 {
            let hits = (0..2000u32)
                .filter(|&i| drop_roll(IVec3::new(i as i32 * 7, 1, -(i as i32)), i % 7, menace).is_some())
                .count();
            let rate = hits as f32 / 2000.0;
            let want = (65 + 10 * menace as u32) as f32 / 100.0;
            assert!((rate - want).abs() < 0.05, "menace {menace}: rate {rate} vs {want}");
        }
    }

    #[test]
    fn upgrades_teach_four_spells_and_never_duplicate() {
        let mut a = Adventure::default();
        a.wand = 2;
        a.begin_journey();
        let found = a.grant_upgrade_spells(2);
        assert_eq!(found.len(), 4);
        assert_ne!(found[0], found[1]);
        assert!(found.iter().all(|&id| a.spell_log.has(id)));
    }

    #[test]
    fn unfound_spells_cannot_be_cast_but_found_ones_can() {
        let scale = VoxelScalePreset::OneMeter;
        let mut w = World::with_seed(WorldType::Superflat, scale, 17);
        let mut p = Player::new();
        p.pos = Vec3::new(0.0, 150.0, 0.0) / scale.meters();
        p.flying = true;
        let eye = p.eye(scale) * scale.meters();
        let mut a = Adventure::default();
        a.wand = 3;
        a.rare_spells = !0;
        a.mana = 100.0;
        a.begin_journey();
        a.loadout.slots = [3, 0, wands::EMPTY, wands::EMPTY];
        a.loadout.aux_slots = [wands::EMPTY; 4];
        a.cast_wand(&mut w, &mut p, eye, Vec3::NEG_Z);
        assert_eq!(a.projectiles.len(), 1, "only the found spell fires");
        assert_eq!(a.projectiles[0].spell, 0);

        a.projectiles.clear();
        a.mana = 100.0;
        a.loadout.cursor = 0;
        a.spell_log.add(3);
        a.cast_wand(&mut w, &mut p, eye, Vec3::NEG_Z);
        assert_eq!(a.projectiles.len(), 1);
        assert_eq!(a.projectiles[0].spell, 3, "once found, the burst is castable");
    }

    #[test]
    fn set_wand_slot_refuses_unfound_spells() {
        let mut a = Adventure::default();
        a.wand = 3;
        a.rare_spells = !0;
        a.begin_journey();
        a.loadout.slots = [0, wands::EMPTY, wands::EMPTY, wands::EMPTY];
        a.set_wand_slot(1, 3);
        assert_eq!(a.loadout.slot(1), wands::EMPTY, "burst is not found yet");
        a.spell_log.add(3);
        a.set_wand_slot(1, 3);
        assert_eq!(a.loadout.slot(1), 3);
    }

    #[test]
    fn seeding_a_new_tier_only_uses_found_spells() {
        let mut deck = wands::Loadout::default();
        deck.slots = [wands::EMPTY; 4];
        let known = |id: u32| id == 9 || id == 3;
        wands::seed_unlocked_slots_known(&mut deck, 2, &known);
        let placed: Vec<u32> = (0..wands::MAX_SLOTS)
            .map(|i| deck.slot(i))
            .filter(|&s| s != wands::EMPTY)
            .collect();
        assert!(!placed.is_empty());
        assert!(placed.iter().all(|&s| known(s)), "{placed:?}");
    }

    #[test]
    fn spell_log_round_trips_through_the_save_block() {
        let mut a = Adventure::default();
        a.begin_journey();
        a.spell_log.add(29);
        a.spell_log.add(70);
        let mut bytes = Vec::new();
        a.encode_spell_log(&mut bytes, true);
        assert_eq!(bytes.len(), 16);
        let mut cursor = 0usize;
        let mut read = || {
            let w = u32::from_le_bytes(bytes[cursor..cursor + 4].try_into().unwrap());
            cursor += 4;
            Ok(w)
        };
        let back = Adventure::decode_spell_log(&mut read, true).unwrap();
        assert_eq!(back, a.spell_log);
        assert!(back.has(29) && back.has(70) && !back.has(3));
    }
}

#[cfg(test)]
mod pacing {
    use super::*;
    use std::collections::HashSet;

    fn fresh(wand: u32) -> Adventure {
        let mut a = Adventure::default();
        a.wand = wand;
        a.begin_journey();
        a
    }

    #[test]
    fn each_successful_guardian_roll_grants_once_while_pool_remains() {
        let mut a = fresh(3);
        let mut b = fresh(3);
        let mut seen = HashSet::new();
        let mut successful = 0;
        for i in 0..1000u32 {
            if a.discovery_pool().is_empty() { break; }
            let site = IVec3::new((i / 4) as i32 * 31, 2, (i / 4) as i32 * -17);
            let roll = drop_roll(site, i % 4, 1);
            assert_eq!(roll, drop_roll(site, i % 4, 1));
            if let Some(salt) = roll {
                successful += 1;
                let id = a.discover_drop(salt).expect("accepted guardian reward is never rerolled away");
                assert_eq!(b.discover_drop(salt), Some(id));
                assert!(seen.insert(id), "duplicate reward");
                assert!(a.spell_log.has(id));
                assert_eq!(seen.len(), successful);
            }
        }
        assert!(successful > 0);
        assert!(a.discovery_pool().is_empty(), "bounded sequence exhausts all rewards");
        assert_eq!(a.spell_log, b.spell_log);
        assert!(seen.iter().all(|&id| a.spell_log.has(id)), "no earlier grant lost");
        assert!(STARTER_SPELLS.iter().all(|&id| a.spell_log.has(id)));
        assert!(!a.spell_log.has(6) && !a.spell_log.has(7));
    }

    #[test]
    fn usable_rewards_are_exhausted_before_future_tiers() {
        let mut a = fresh(1);
        let usable: HashSet<_> = a.current_tier_pool().into_iter().collect();
        let ahead: HashSet<_> = a.discovery_pool().into_iter().filter(|id| !usable.contains(id)).collect();
        assert!(!usable.is_empty() && !ahead.is_empty());
        let mut seen = HashSet::new();
        for salt in 0..usable.len() as u32 {
            let id = a.discover_drop(salt).expect("usable reward");
            assert!(usable.contains(&id), "future tier granted too early");
            assert!(seen.insert(id));
        }
        assert_eq!(seen, usable);
        assert!(a.current_tier_pool().is_empty());
        assert!(ahead.contains(&a.discover_drop(999).expect("future tier remains")));
    }

    #[test]
    fn final_usable_reward_is_never_rejected() {
        let initial = fresh(1);
        let usable = initial.current_tier_pool();
        assert!(!usable.is_empty());
        let last = usable[0];
        for salt in 0..200 {
            let mut a = fresh(1);
            for &id in &usable[1..] { a.spell_log.add(id); }
            assert_eq!(a.current_tier_pool(), vec![last]);
            assert_eq!(a.discover_drop(salt), Some(last));
            assert!(a.spell_log.has(last));
            assert!(a.current_tier_pool().is_empty());
        }
    }

    #[test]
    fn guaranteed_and_rolled_rewards_grant_the_same_eligible_set() {
        let mut guaranteed = fresh(3);
        let mut rolled = fresh(3);
        let expected: HashSet<_> = guaranteed.discovery_pool().into_iter().collect();
        let mut seen = HashSet::new();
        for salt in 0..expected.len() as u32 {
            let id = guaranteed.discover_with(salt).expect("guaranteed reward remains");
            assert_eq!(rolled.discover_drop(salt), Some(id));
            assert!(seen.insert(id));
        }
        assert_eq!(seen, expected);
        assert_eq!(guaranteed.spell_log, rolled.spell_log);
        assert_eq!(guaranteed.discover_with(999), None);
        assert_eq!(rolled.discover_drop(999), None);
    }
}
