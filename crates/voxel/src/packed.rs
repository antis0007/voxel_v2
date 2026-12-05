//! Compact block arrays for regenerable caches: one value, a palette, or dense.
//!
//! Palette order is first appearance, so equal inputs pack to equal bytes.
use engine_content::BlockId;

/// Widest palette stored as indices. An index is at most a byte, half a plain id, so every array
/// with this many distinct blocks or fewer packs smaller than dense.
pub const MAX_PALETTE: usize = 256;

/// Block array held as one value, palette indices or plain ids.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackedBlocks {
    Uniform { block: BlockId, len: usize },
    /// `bits` (1, 2, 4 or 8) per cell, low cell first in each word.
    Indexed { palette: Box<[BlockId]>, bits: u8, words: Box<[u64]>, len: usize },
    Dense(Box<[BlockId]>),
}

fn index_bits(distinct: usize) -> u8 {
    match distinct {
        0..=2 => 1,
        3..=4 => 2,
        5..=16 => 4,
        _ => 8,
    }
}

/// Palette slot not yet assigned. Wider than a slot so no real slot equals it.
const NO_ENTRY: u16 = u16::MAX;

impl PackedBlocks {
    /// Packs `blocks` into the smallest of the three forms.
    pub fn pack(blocks: &[BlockId]) -> Self {
        let Some(&first) = blocks.first() else { return Self::Dense(Box::default()) };
        // One value is the common case for sky and deep rock; it needs no table.
        if blocks.iter().all(|&block| block == first) {
            return Self::Uniform { block: first, len: blocks.len() };
        }
        let mut slot = [NO_ENTRY; BlockId::COUNT];
        let mut palette = Vec::with_capacity(16);
        for &block in blocks {
            let entry = &mut slot[block as usize];
            if *entry == NO_ENTRY {
                if palette.len() == MAX_PALETTE {
                    return Self::Dense(blocks.into());
                }
                *entry = palette.len() as u16;
                palette.push(block);
            }
        }
        let bits = index_bits(palette.len());
        let per_word = 64 / usize::from(bits);
        let words = blocks
            .chunks(per_word)
            .map(|cells| {
                cells.iter().enumerate().fold(0u64, |word, (k, &block)| {
                    word | u64::from(slot[block as usize]) << (k * usize::from(bits))
                })
            })
            .collect();
        Self::Indexed { palette: palette.into(), bits, words, len: blocks.len() }
    }

    pub fn len(&self) -> usize {
        match self {
            Self::Uniform { len, .. } | Self::Indexed { len, .. } => *len,
            Self::Dense(blocks) => blocks.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The single block when every cell holds the same one.
    pub fn uniform(&self) -> Option<BlockId> {
        match self {
            Self::Uniform { block, .. } => Some(*block),
            _ => None,
        }
    }

    /// Block at `index`, or `None` past the end.
    pub fn get(&self, index: usize) -> Option<BlockId> {
        if index >= self.len() {
            return None;
        }
        match self {
            Self::Uniform { block, .. } => Some(*block),
            Self::Dense(blocks) => blocks.get(index).copied(),
            Self::Indexed { palette, bits, words, .. } => {
                // `bits` is a power of two, so the word and the offset in it are a shift and a mask.
                let shift = bits.trailing_zeros();
                let word = words.get(index >> (6 - shift))?;
                let entry = (word >> ((index & ((64 >> shift) - 1)) << shift)) & ((1u64 << bits) - 1);
                palette.get(entry as usize).copied()
            }
        }
    }

    /// Replaces `out` with the plain ids, reusing its allocation.
    pub fn unpack_into(&self, out: &mut Vec<BlockId>) {
        out.clear();
        match self {
            Self::Uniform { block, len } => out.resize(*len, *block),
            Self::Dense(blocks) => out.extend_from_slice(blocks),
            Self::Indexed { palette, bits, words, len } => {
                let Some(&first) = palette.first() else { return };
                // A full table indexed by a byte needs no bounds check.
                let mut table = [first; MAX_PALETTE];
                for (entry, &block) in table.iter_mut().zip(palette.iter()) {
                    *entry = block;
                }
                let bits = usize::from(*bits);
                let per_word = 64 / bits;
                let mask = (1u64 << bits) - 1;
                out.reserve_exact(*len);
                for (&word, start) in words.iter().zip((0..*len).step_by(per_word)) {
                    let cells = per_word.min(*len - start);
                    out.extend((0..cells).map(|k| table[usize::from(((word >> (k * bits)) & mask) as u8)]));
                }
            }
        }
    }

    pub fn unpack(&self) -> Vec<BlockId> {
        let mut out = Vec::new();
        self.unpack_into(&mut out);
        out
    }

    /// Heap bytes this value owns.
    pub fn allocation_bytes(&self) -> usize {
        match self {
            Self::Uniform { .. } => 0,
            Self::Indexed { palette, words, .. } => size_of_val(&palette[..]) + size_of_val(&words[..]),
            Self::Dense(blocks) => size_of_val(&blocks[..]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_content::ALL_BLOCK_IDS;
    use proptest::prelude::*;

    const PADDED: usize = 34 * 34 * 34;

    fn striped(distinct: usize, len: usize) -> Vec<BlockId> {
        (0..len).map(|i| ALL_BLOCK_IDS[(i * 7 + i / 5) % distinct]).collect()
    }

    fn round_trips(blocks: &[BlockId]) -> PackedBlocks {
        let packed = PackedBlocks::pack(blocks);
        assert_eq!(packed.len(), blocks.len());
        assert_eq!(packed.unpack(), blocks);
        for index in (0..blocks.len()).step_by(97).chain(blocks.len().saturating_sub(70)..blocks.len()) {
            assert_eq!(packed.get(index), Some(blocks[index]), "cell {index}");
        }
        assert_eq!(packed.get(blocks.len()), None);
        packed
    }

    #[test]
    fn one_value_source_owns_no_heap() {
        let packed = round_trips(&vec![BlockId::Stone; PADDED]);
        assert_eq!(packed.uniform(), Some(BlockId::Stone));
        assert_eq!(packed.allocation_bytes(), 0);
    }

    #[test]
    fn palette_widths_follow_the_distinct_count() {
        for (distinct, bits) in [(2, 1), (3, 2), (4, 2), (5, 4), (16, 4), (17, 8), (200, 8)] {
            let packed = round_trips(&striped(distinct, PADDED));
            let PackedBlocks::Indexed { bits: got, words, .. } = &packed else {
                panic!("{distinct} ids should be indexed, got {packed:?}");
            };
            assert_eq!(*got, bits, "{distinct} ids");
            assert_eq!(words.len(), (PADDED * usize::from(bits)).div_ceil(64));
        }
    }

    #[test]
    fn a_byte_palette_is_half_of_dense_and_bytes_count_the_id_width() {
        let packed = round_trips(&striped(17, PADDED));
        assert!(matches!(packed, PackedBlocks::Indexed { bits: 8, .. }));
        let dense = PADDED * size_of::<BlockId>();
        assert!(packed.allocation_bytes() <= dense / 2 + 64, "{} of {dense}", packed.allocation_bytes());
        assert_eq!(PackedBlocks::Dense(striped(17, PADDED).into()).allocation_bytes(), dense);
    }

    #[test]
    fn empty_and_ragged_lengths_round_trip() {
        round_trips(&[]);
        for len in [1, 15, 16, 17, 63, 64, 65, 129] {
            for distinct in [1, 2, 3, 9] {
                round_trips(&striped(distinct, len));
            }
        }
    }

    #[test]
    fn equal_inputs_pack_to_equal_values() {
        let blocks = striped(6, 4096);
        assert_eq!(PackedBlocks::pack(&blocks), PackedBlocks::pack(&blocks));
    }

    proptest! {
        #[test]
        fn any_block_array_round_trips(
            distinct in 1usize..40,
            picks in proptest::collection::vec(any::<u16>(), 0..600),
        ) {
            let distinct = distinct.min(ALL_BLOCK_IDS.len());
            let blocks: Vec<BlockId> =
                picks.iter().map(|&p| ALL_BLOCK_IDS[usize::from(p) % distinct]).collect();
            let packed = PackedBlocks::pack(&blocks);
            prop_assert_eq!(packed.unpack(), blocks);
        }
    }
}
