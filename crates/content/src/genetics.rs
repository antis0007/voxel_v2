//! `assets/genetics.ron`: allele pairs with dominance order. One evaluator (`express`) is the
//! shared inheritance rule for crops, breeding and mutants. Wired into crop yield, saplings and
//! livestock drops; not yet saved or used by bees. Seeded draws use `inherit` with a caller-supplied hash.
//! Evidence view: `analyze` (one locus) and `analyze_genome` (every locus in table order) report both
//! alleles, the dominant/expressed allele, its value and homozygous vs heterozygous, using `express`.
use serde::Deserialize;

const FILE: &str = "assets/genetics.ron";
pub const GENETICS_RON: &str = include_str!("../../../assets/genetics.ron");

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trait {
    pub name: String,
    /// Ordered most dominant first: (allele name, phenotype value).
    pub alleles: Vec<(String, u32)>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mutation {
    pub trait_name: String,
    pub needs: String,
    pub into: String,
    pub chance_per_mille: u32,
    /// Optional plane gates; unset means no requirement.
    #[serde(default)]
    pub min_temp_c: Option<i32>,
    #[serde(default)]
    pub max_temp_c: Option<i32>,
    #[serde(default)]
    pub min_humidity_per_mille: Option<u32>,
    #[serde(default)]
    pub min_light: Option<u32>,
    #[serde(default)]
    pub max_light: Option<u32>,
    #[serde(default)]
    pub needs_flower: bool,
}

/// Ambient readings at the breeding spot (temperature, humidity, light, flower nearby).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ambient {
    pub temp_c: i32,
    pub humidity_per_mille: u32,
    pub light: u32,
    pub flower: bool,
}

impl Mutation {
    pub fn gate_open(&self, a: &Ambient) -> bool {
        self.min_temp_c.is_none_or(|v| a.temp_c >= v)
            && self.max_temp_c.is_none_or(|v| a.temp_c <= v)
            && self.min_humidity_per_mille.is_none_or(|v| a.humidity_per_mille >= v)
            && self.min_light.is_none_or(|v| a.light >= v)
            && self.max_light.is_none_or(|v| a.light <= v)
            && (!self.needs_flower || a.flower)
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Table {
    pub traits: Vec<Trait>,
    pub mutations: Vec<Mutation>,
}

/// An allele pair, stored as indices into the trait's allele list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pair(pub u8, pub u8);

/// Allele evidence shown by an analyzer, instead of a bare mastery flag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlleleEvidence {
    pub trait_name: String,
    pub first: String,
    pub second: String,
    pub dominant: String,
    pub value: u32,
    pub homozygous: bool,
}

impl Table {
    pub fn parse(text: &str) -> Result<Table, Vec<String>> {
        let t: Table = ron::from_str(text).map_err(|e| vec![format!("{FILE}:{e}")])?;
        let mut errs = Vec::new();
        for m in &t.mutations {
            let ok = t.find(&m.trait_name).is_some_and(|tr| {
                tr.alleles.iter().any(|a| a.0 == m.needs) && tr.alleles.iter().any(|a| a.0 == m.into)
            });
            if !ok {
                errs.push(format!("{FILE}: mutation on unknown trait/allele {}", m.trait_name));
            }
        }
        if errs.is_empty() { Ok(t) } else { Err(errs) }
    }

    pub fn find(&self, name: &str) -> Option<&Trait> {
        self.traits.iter().find(|t| t.name == name)
    }

    /// Phenotype of a pair: the dominant (lowest-index) allele's value.
    pub fn express(&self, trait_name: &str, pair: Pair) -> Option<u32> {
        let t = self.find(trait_name)?;
        t.alleles.get(pair.0.min(pair.1) as usize).map(|a| a.1)
    }

    /// Analyzer readout for one locus: both allele names, which one wins, and the value.
    pub fn analyze(&self, trait_name: &str, pair: Pair) -> Option<AlleleEvidence> {
        let t = self.find(trait_name)?;
        let first = t.alleles.get(pair.0 as usize)?;
        let second = t.alleles.get(pair.1 as usize)?;
        let winner = pair.0.min(pair.1);
        Some(AlleleEvidence {
            trait_name: t.name.clone(),
            first: first.0.clone(),
            second: second.0.clone(),
            dominant: t.alleles[winner as usize].0.clone(),
            value: self.express(trait_name, pair)?,
            homozygous: pair.0 == pair.1,
        })
    }

    /// Genome-wide analyzer readout: one `AlleleEvidence` per locus, in trait table order (the
    /// same order as `inherit_all`). A pair index outside its trait's allele list, or a locus
    /// beyond the table, returns an error naming the trait instead of panicking. Read-only.
    pub fn analyze_genome(&self, genome: &[Pair]) -> Result<Vec<AlleleEvidence>, String> {
        if genome.len() > self.traits.len() {
            return Err(format!("{FILE}: genome has {} loci, table has {} traits (extra locus)", genome.len(), self.traits.len()));
        }
        self.traits
            .iter()
            .zip(genome)
            .map(|(t, p)| {
                self.analyze(&t.name, *p).ok_or_else(|| {
                    let bad = if p.0 as usize >= t.alleles.len() { p.0 } else { p.1 };
                    format!("{FILE}: trait {} has no allele index {bad} ({} alleles)", t.name, t.alleles.len())
                })
            })
            .collect()
    }

    /// Child pair from two parents using a seeded hash: one allele from each parent, then an
    /// optional mutation of the first allele. No wall clock; the caller supplies `hash`.
    pub fn inherit(&self, trait_name: &str, a: Pair, b: Pair, hash: u64) -> Option<Pair> {
        self.inherit_in(trait_name, a, b, hash, None)
    }

    /// Like `inherit`, but mutations with plane gates only fire when `ambient` satisfies them.
    /// `None` ignores gates (legacy behaviour).
    pub fn inherit_in(&self, trait_name: &str, a: Pair, b: Pair, hash: u64, ambient: Option<&Ambient>) -> Option<Pair> {
        let t = self.find(trait_name)?;
        let pick = |p: Pair, bit: u64| if hash >> bit & 1 == 0 { p.0 } else { p.1 };
        let mut child = Pair(pick(a, 0), pick(b, 1));
        let roll = ((hash >> 8) % 1000) as u32;
        for m in self.mutations.iter().filter(|m| m.trait_name == trait_name) {
            let (Some(from), Some(to)) = (
                t.alleles.iter().position(|x| x.0 == m.needs),
                t.alleles.iter().position(|x| x.0 == m.into),
            ) else {
                continue;
            };
            if ambient.is_some_and(|a| !m.gate_open(a)) {
                continue;
            }
            if child.0 as usize == from && child.1 as usize == from && roll < m.chance_per_mille {
                child.0 = to as u8;
            }
        }
        Some(child)
    }

    /// Inherit every trait in table order. Per-locus hash is a pure integer mix of `seed` and
    /// the trait index, so crops, bees, trees and mutants get identical output for identical
    /// inputs, independent of caller. Missing parent loci default to the last allele pair.
    pub fn inherit_all(&self, a: &[Pair], b: &[Pair], seed: u64, ambient: Option<&Ambient>) -> Vec<Pair> {
        self.traits
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let fallback = Pair(t.alleles.len().saturating_sub(1) as u8, t.alleles.len().saturating_sub(1) as u8);
                let pa = a.get(i).copied().unwrap_or(fallback);
                let pb = b.get(i).copied().unwrap_or(fallback);
                self.inherit_in(&t.name, pa, pb, locus_hash(seed, i as u64), ambient).unwrap_or(pa)
            })
            .collect()
    }
}

/// Extra product from a dominant high "yield" allele, for a plant or animal identified by
/// `seed`. Parents are derived from the seed (genes are not stored). Integer only.
pub fn yield_bonus_for(seed: u64, ambient: &Ambient) -> u32 {
    match trait_value_for(seed, "yield", ambient) {
        Some(3) => 1,
        _ => 0,
    }
}

/// Expressed value of one trait for the individual identified by `seed` (seed-derived parents).
pub fn trait_value_for(seed: u64, trait_name: &str, ambient: &Ambient) -> Option<u32> {
    let table = Table::parse(GENETICS_RON).ok()?;
    let parent = |salt: u64| -> Vec<Pair> {
        table.traits.iter().enumerate().map(|(i, t)| {
            let h = locus_hash(seed, salt + i as u64);
            let k = t.alleles.len().max(1) as u64;
            Pair((h % k) as u8, ((h >> 16) % k) as u8)
        }).collect()
    };
    let child = table.inherit_all(&parent(100), &parent(200), seed, Some(ambient));
    let idx = table.traits.iter().position(|t| t.name == trait_name)?;
    child.get(idx).and_then(|p| table.express(trait_name, *p))
}

/// Read-only probe: allele evidence for every trait of the individual identified by `seed`
/// (same seed-derived parents as `trait_value_for`), plus the yield bonus.
pub fn probe_for(seed: u64, ambient: &Ambient) -> Option<(Vec<AlleleEvidence>, u32)> {
    let table = Table::parse(GENETICS_RON).ok()?;
    let parent = |salt: u64| -> Vec<Pair> {
        table.traits.iter().enumerate().map(|(i, t)| {
            let h = locus_hash(seed, salt + i as u64);
            let k = t.alleles.len().max(1) as u64;
            Pair((h % k) as u8, ((h >> 16) % k) as u8)
        }).collect()
    };
    let child = table.inherit_all(&parent(100), &parent(200), seed, Some(ambient));
    let ev = table.traits.iter().zip(child.iter()).filter_map(|(t, p)| table.analyze(&t.name, *p)).collect();
    Some((ev, yield_bonus_for(seed, ambient)))
}

/// Splitmix64 finaliser over (seed, locus); integer only.
pub fn locus_hash(seed: u64, locus: u64) -> u64 {
    let mut z = seed.wrapping_add(locus.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}
