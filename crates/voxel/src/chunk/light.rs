//! Optional 8³ resident light planes. Region records still use packed light bytes.
const BRICK_EDGE: usize = 8;
const CELLS: usize = BRICK_EDGE * BRICK_EDGE * BRICK_EDGE;
const AXIS: usize = engine_core::CHUNK_SIZE as usize;
const BRICKS_PER_AXIS: usize = AXIS / BRICK_EDGE;
const BRICKS: usize = BRICKS_PER_AXIS * BRICKS_PER_AXIS * BRICKS_PER_AXIS;
const VOLUME: usize = AXIS * AXIS * AXIS;
const LIGHT_BLOCK: u16 = 1 << 6;
const LIGHT_SKY: u16 = 1 << 5;

#[derive(Clone, Debug, PartialEq, Eq)]
struct LightPlane {
    cells: u16,
    bytes: [u8; CELLS / 2],
}

impl LightPlane {
    fn get(&self, cell: usize) -> u8 {
        (self.bytes[cell / 2] >> ((cell % 2) * 4)) & 15
    }

    fn set(&mut self, cell: usize, value: u8) {
        let old = self.get(cell);
        let shift = (cell % 2) * 4;
        let byte = &mut self.bytes[cell / 2];
        *byte = (*byte & !(15 << shift)) | (value << shift);
        self.cells = self.cells + u16::from(value != 0) - u16::from(old != 0);
    }
}

// Block slots precede sky slots; only planes with nonzero cells own a page.
const SLOTS: usize = 2 * BRICKS;
type Table = [Option<Box<LightPlane>>; SLOTS];
const TABLE_BYTES: usize = size_of::<Table>();
const PAGE_BYTES: usize = size_of::<LightPlane>();

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkLight {
    bricks: Option<Box<Table>>,
    pages: usize,
    byte_cap: usize,
}

impl Default for ChunkLight {
    fn default() -> Self {
        Self::with_byte_cap(Self::BYTE_CAP)
    }
}

impl ChunkLight {
    /// The admission cap includes the slot table and every brick header/payload.
    /// Enclosing chunk metadata is accounted separately by the residency owner.
    pub const BYTE_CAP: usize = TABLE_BYTES + SLOTS * PAGE_BYTES;
    /// Enough to hold one channel in one brick, plus its slot table.
    pub const ONE_BRICK_BYTES: usize = TABLE_BYTES + PAGE_BYTES;

    pub fn with_byte_cap(byte_cap: usize) -> Self {
        Self {
            bricks: None,
            pages: 0,
            byte_cap: byte_cap.min(Self::BYTE_CAP),
        }
    }

    pub fn allocated_bytes(&self) -> usize {
        if self.bricks.is_some() {
            TABLE_BYTES + self.pages * PAGE_BYTES
        } else {
            0
        }
    }

    pub fn reserved_bytes(&self) -> usize {
        self.byte_cap
    }

    fn location(index: usize) -> (usize, usize) {
        assert!(index < VOLUME);
        let x = index % AXIS;
        let z = index / AXIS % AXIS;
        let y = index / (AXIS * AXIS);
        let brick =
            (y / BRICK_EDGE * BRICKS_PER_AXIS + z / BRICK_EDGE) * BRICKS_PER_AXIS + x / BRICK_EDGE;
        let cell = (y % BRICK_EDGE * BRICK_EDGE + z % BRICK_EDGE) * BRICK_EDGE + x % BRICK_EDGE;
        (brick, cell)
    }

    pub fn presence(&self, index: usize) -> u16 {
        let (brick, _) = Self::location(index);
        self.bricks.as_ref().map_or(0, |table| {
            (u16::from(table[brick].is_some()) * LIGHT_BLOCK)
                | (u16::from(table[brick + BRICKS].is_some()) * LIGHT_SKY)
        })
    }

    pub fn get(&self, index: usize) -> u8 {
        let (brick, cell) = Self::location(index);
        self.bricks.as_ref().map_or(0, |table| {
            let block = table[brick].as_ref().map_or(0, |page| page.get(cell));
            let sky = table[brick + BRICKS].as_ref().map_or(0, |page| page.get(cell));
            block | (sky << 4)
        })
    }

    pub fn packed(&self) -> impl Iterator<Item = u8> + '_ {
        (0..VOLUME).map(|index| self.get(index))
    }

    pub fn from_packed(bytes: &[u8]) -> Self {
        assert_eq!(bytes.len(), VOLUME);
        let mut light = Self::default();
        for (index, &value) in bytes.iter().enumerate().filter(|(_, value)| **value != 0) {
            assert!(light.set(index, value), "the default cap fits every brick");
        }
        light
    }

    /// False means admission denied and leaves the previous state unchanged.
    pub fn set(&mut self, index: usize, value: u8) -> bool {
        let (brick, cell) = Self::location(index);
        if self.bricks.is_none() && value == 0 {
            return true;
        }
        let mut writes = [(brick, value & 15), (brick + BRICKS, value >> 4)];
        let mut pages = self.pages;
        for (slot, level) in writes {
            match self.bricks.as_ref().and_then(|table| table[slot].as_ref()) {
                None if level != 0 => pages += 1,
                Some(page) if level == 0 && page.cells == 1 && page.get(cell) != 0 => {
                    pages -= 1;
                }
                _ => {}
            }
        }
        if pages != 0 && TABLE_BYTES + pages * PAGE_BYTES > self.byte_cap {
            return false;
        }
        // Release a page before adding another when a write swaps channels at the cap.
        if writes[1].1 == 0 {
            writes.swap(0, 1);
        }
        let table = self.bricks.get_or_insert_with(|| Box::new(std::array::from_fn(|_| None)));
        for (slot, level) in writes {
            let entry = &mut table[slot];
            if level != 0 {
                entry.get_or_insert_with(|| Box::new(LightPlane {
                    cells: 0,
                    bytes: [0; CELLS / 2],
                })).set(cell, level);
            } else if let Some(page) = entry.as_mut() {
                page.set(cell, 0);
                if page.cells == 0 {
                    *entry = None;
                }
            }
        }
        self.pages = pages;
        if pages == 0 {
            self.bricks = None;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_channels_allocate_independently_and_release_the_last_page() {
        let mut light = ChunkLight::with_byte_cap(ChunkLight::ONE_BRICK_BYTES);
        assert!(light.set(0, 0x0e));
        assert_eq!(light.presence(0), LIGHT_BLOCK);
        assert_eq!(light.allocated_bytes(), ChunkLight::ONE_BRICK_BYTES);

        assert!(!light.set(0, 0x9e));
        assert_eq!(light.get(0), 0x0e);
        assert_eq!(light.presence(0), LIGHT_BLOCK);
        assert!(light.set(0, 0x90));
        assert_eq!(light.presence(0), LIGHT_SKY);
        assert_eq!(light.allocated_bytes(), ChunkLight::ONE_BRICK_BYTES);

        let mut packed: Vec<_> = light.packed().collect();
        packed[BRICK_EDGE] = 0x5b;
        let restored = ChunkLight::from_packed(&packed);
        assert_eq!(restored.presence(0), LIGHT_SKY);
        assert_eq!(restored.presence(BRICK_EDGE), LIGHT_SKY | LIGHT_BLOCK);
        assert!(restored.packed().eq(packed));

        assert!(light.set(0, 0));
        assert_eq!(light.presence(0), 0);
        assert_eq!(light.allocated_bytes(), 0);
    }
}
