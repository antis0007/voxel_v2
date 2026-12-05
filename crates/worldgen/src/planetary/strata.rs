//! A rock column in body coordinates. Water, talus, and exposed blocks
//! read the same contacts even when a canyon crosses a solve tile.
use engine_content::BlockId;
use glam::DVec3;

use super::{SEA, noise, smooth};

/// Mean spacing of thin interbeds (gate 740). Each cell holds one bed that
/// starts up to `INTERBED_JITTER_M` into it, so neighbours lie 3 to 8 m apart.
const INTERBED_PERIOD_M: f64 = 5.5;
const INTERBED_JITTER_M: f64 = 2.5;
/// Formations at least this thick, metres, carry interbeds.
const INTERBED_MIN_FORMATION_M: f64 = 6.0;
/// Clear rock kept between an interbed and its formation's contacts, metres.
const INTERBED_MARGIN_M: f64 = 1.0;

fn interbed_hash(seed: u32, cell: i64, salt: u64) -> f64 {
    let mut x = u64::from(seed) ^ (cell as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ salt.wrapping_mul(0xD1B5_4A32_D192_ED03);
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    (x >> 11) as f64 / (1u64 << 53) as f64
}

/// Thin interbed (gate 740) at stratigraphic height `s` metres: its base, top
/// and whether it takes the rock of the formation above (else below), or
/// `None` between interbeds. Only a function of seed and `s`, so a tilted
/// package that reads `s` along its dip keeps the interbeds on the dip.
pub(super) fn interbed(seed: u32, s: f64) -> Option<(f64, f64, bool)> {
    if !s.is_finite() { return None; }
    let cell = (s / INTERBED_PERIOD_M).floor();
    let key = cell as i64;
    let base = cell * INTERBED_PERIOD_M + INTERBED_JITTER_M * interbed_hash(seed, key, 1);
    let top = base + 0.5 + interbed_hash(seed, key, 2);
    (s >= base && s < top).then(|| (base, top, interbed_hash(seed, key, 3) >= 0.5))
}

/// True when an interbed spanning `base..top` fits inside a formation spanning
/// `lo..hi` (all metres) with the margin kept clear at both contacts.
pub(super) fn interbed_fits(base: f64, top: f64, lo: f64, hi: f64) -> bool {
    hi - lo >= INTERBED_MIN_FORMATION_M && base >= lo + INTERBED_MARGIN_M && top <= hi - INTERBED_MARGIN_M
}

/// Gate 740 on a repeating bedding package whose band spans `lo..hi` of each
/// `interval` (metres): `Some(true)` inside an interbed of the band (shows the
/// rock between bands), `Some(false)` inside an interbed of the rock between
/// bands (shows the band's rock), else `None`. Same `interbed` lookup.
pub(super) fn banded_interbed(seed: u32, bed: f64, interval: f64, lo: f64, hi: f64) -> Option<bool> {
    if (lo..hi).contains(&bed) {
        let (base, top, _) = interbed(seed, bed)?;
        return interbed_fits(base, top, lo, hi).then_some(true);
    }
    let s = if bed < lo { bed + interval } else { bed };
    let (base, top, _) = interbed(seed, s)?;
    interbed_fits(base, top, hi, lo + interval).then_some(false)
}

#[derive(Clone, Copy)]
pub(super) struct Column {
    seed: u32,
    datum: f64,
    stretch: f64,
    coal: f64,
    beds: f64,
    carbonate: f64,
}

const CONTACTS: [f64; 9] = [-60.0, -24.0, 5.0, 31.0, 57.0, 91.0, 137.0, 191.0, 263.0];
const STRENGTH: [f64; 10] = [1.26, 0.78, 1.66, 0.69, 1.90, 0.75, 1.70, 0.80, 1.46, 1.18];

impl Column {
    pub fn new(seed: u32, body: DVec3, collision: f64, carbonate: f64, rift: f64, offset: f64) -> Self {
        let broad_dip = (noise(seed, body / 4100.0, 279_011) - 0.5) * 156.0;
        let folded = (noise(seed, body / 1280.0, 279_023) - 0.5) * (10.0 + 44.0 * collision);
        Self {
            seed,
            datum: SEA + 10.0 + broad_dip + folded + offset,
            stretch: 0.72 + 0.54 * noise(seed, body / 3600.0, 279_031),
            coal: 1.7 * smooth(0.44, 0.67, noise(seed, body / 1700.0, 279_039)),
            beds: (1.0 - 0.55 * smooth(0.30, 0.80, collision))
                * (1.0 - smooth(0.10, 0.27, rift)),
            carbonate,
        }
    }

    fn layer(self, height: f64) -> (usize, f64) {
        let depth = (height - self.datum) / self.stretch;
        (CONTACTS.partition_point(|&contact| depth >= contact), depth)
    }

    /// Index and thickness in metres of the bed at a height (generator 739).
    /// The open bottom and top beds report the thickness of their neighbour.
    pub fn bed(self, height: f64) -> (usize, f64) {
        let (layer, _) = self.layer(height);
        let i = layer.clamp(1, CONTACTS.len() - 1);
        (layer, (CONTACTS[i] - CONTACTS[i - 1]) * self.stretch)
    }

    /// The interbed (gate 740) at a height inside a bounded formation: the
    /// neighbour layer whose rock it takes, its thickness in metres and a
    /// height inside that neighbour.
    fn interbed_at(self, height: f64) -> Option<(usize, f64, f64)> {
        let (layer, _) = self.layer(height);
        if layer == 0 || layer >= CONTACTS.len() { return None; }
        let lo = CONTACTS[layer - 1] * self.stretch;
        let hi = CONTACTS[layer] * self.stretch;
        let (base, top, above) = interbed(self.seed, height - self.datum)?;
        if !interbed_fits(base, top, lo, hi) { return None; }
        Some(if above { (layer + 1, top - base, self.datum + hi + 0.5) }
             else { (layer - 1, top - base, self.datum + lo - 0.5) })
    }

    /// `bed` through the gate: from 740 an interbed reports its own index
    /// (the neighbour formation it repeats) and thickness.
    pub fn bed_for(self, generator: u32, height: f64) -> (usize, f64) {
        if engine_voxel::uses_thin_interbeds(generator)
            && let Some((layer, thick, _)) = self.interbed_at(height)
        {
            return (layer, thick);
        }
        self.bed(height)
    }

    /// `block` through the gate: from 740 an interbed shows the rock of the
    /// adjacent formation it repeats. Older generators are unchanged.
    pub fn block_for(self, generator: u32, height: f64) -> BlockId {
        if engine_voxel::uses_thin_interbeds(generator)
            && let Some((_, _, inside)) = self.interbed_at(height)
        {
            return self.block(inside);
        }
        self.block(height)
    }

    /// `resistance` through the gate: from 740 an interbed resists like the
    /// adjacent formation it repeats, so slope-tile risers step at interbeds
    /// on the same `interbed` lookup. Older generators are unchanged.
    pub fn resistance_for(self, generator: u32, height: f64) -> f64 {
        if engine_voxel::uses_thin_interbeds(generator)
            && let Some((_, _, inside)) = self.interbed_at(height)
        {
            return self.resistance(inside);
        }
        self.resistance(height)
    }

    pub fn resistance(self, height: f64) -> f64 {
        let (layer, depth) = self.layer(height);
        let mut strength = STRENGTH[layer];
        if layer > 0 {
            let contact = CONTACTS[layer - 1];
            strength += 0.5 * (STRENGTH[layer - 1] - strength) * (1.0 - smooth(contact, contact + 2.5, depth));
        }
        if let Some(&contact) = CONTACTS.get(layer) {
            strength += 0.5 * (STRENGTH[layer + 1] - strength) * smooth(contact - 2.5, contact, depth);
        }
        1.0 + (strength - 1.0) * self.beds
    }

    pub fn block(self, height: f64) -> BlockId {
        let (layer, depth) = self.layer(height);
        if self.beds < 0.40 { return BlockId::Stone; }
        if self.carbonate < 0.58 && (depth - 50.0).abs() < self.coal {
            return BlockId::CoalOre;
        }
        match layer {
            2 | 4 | 6 | 8 if self.carbonate > 0.48 => BlockId::Limestone,
            1 | 3 | 5 | 7 | 9 => BlockId::Sandstone,
            _ => BlockId::Stone,
        }
    }
}
