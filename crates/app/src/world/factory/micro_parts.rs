//! Shared per-face occupancy for material-cut covers and functional face parts.
//! Kinds come from assets/micro_parts.ron. Not yet wired into the world save or
//! the placement UI; `encode`/`decode` are the standalone save contract.
use glam::IVec3;
use std::collections::BTreeMap;

#[derive(serde::Deserialize, Clone, Debug)]
pub struct Kind {
    pub id: String,
    pub footprint: u8,
    pub cost: u32,
    pub functional: bool,
}

const RON: &str = include_str!("../../../../../assets/micro_parts.ron");
static KINDS: std::sync::LazyLock<Vec<Kind>> = std::sync::LazyLock::new(|| {
    ron::from_str(RON).unwrap_or_else(|error| {
        eprintln!("[assets] micro_parts.ron refused: {error}");
        Vec::new()
    })
});

pub fn kind(id: &str) -> Option<&'static Kind> {
    KINDS.iter().find(|k| k.id == id)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub kind: u16,
    pub footprint: u8,
    pub cost: u32,
}

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Faces {
    slots: BTreeMap<(i32, i32, i32, u8), Vec<Part>>,
}

impl Faces {
    fn key(p: IVec3, face: u8) -> (i32, i32, i32, u8) {
        (p.x, p.y, p.z, face)
    }

    pub fn occupied(&self, p: IVec3, face: u8) -> u8 {
        self.slots
            .get(&Self::key(p, face))
            .map_or(0, |v| v.iter().fold(0, |m, part| m | part.footprint))
    }

    /// Place a part; rejects overlap with any part already on the face.
    /// Returns the cost to deduct from the player.
    pub fn place(&mut self, p: IVec3, face: u8, id: &str) -> Option<u32> {
        if face >= 6 {
            return None;
        }
        let index = KINDS.iter().position(|k| k.id == id)?;
        let k = &KINDS[index];
        if self.occupied(p, face) & k.footprint != 0 {
            return None;
        }
        self.slots.entry(Self::key(p, face)).or_default().push(Part {
            kind: index as u16,
            footprint: k.footprint,
            cost: k.cost,
        });
        Some(k.cost)
    }

    /// Remove the part covering `quadrant` (0..4); returns its stored cost for refund.
    pub fn remove(&mut self, p: IVec3, face: u8, quadrant: u8) -> Option<u32> {
        let key = Self::key(p, face);
        let list = self.slots.get_mut(&key)?;
        let at = list.iter().position(|part| part.footprint >> quadrant & 1 != 0)?;
        let part = list.remove(at);
        if list.is_empty() {
            self.slots.remove(&key);
        }
        Some(part.cost)
    }

    pub fn encode(&self, out: &mut Vec<u8>) {
        let count: u32 = self.slots.values().map(|v| v.len() as u32).sum();
        out.extend(count.to_le_bytes());
        for (&(x, y, z, face), list) in &self.slots {
            for part in list {
                for v in [x, y, z] {
                    out.extend(v.to_le_bytes());
                }
                out.push(face);
                out.extend(part.kind.to_le_bytes());
                out.push(part.footprint);
                out.extend(part.cost.to_le_bytes());
            }
        }
    }

    pub fn decode(input: &mut &[u8]) -> Option<Self> {
        fn take<'a>(input: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
            let (head, rest) = input.split_at_checked(n)?;
            *input = rest;
            Some(head)
        }
        let count = u32::from_le_bytes(take(input, 4)?.try_into().ok()?);
        let mut faces = Self::default();
        for _ in 0..count {
            let mut c = [0i32; 3];
            for v in &mut c {
                *v = i32::from_le_bytes(take(input, 4)?.try_into().ok()?);
            }
            let face = take(input, 1)?[0];
            let kind = u16::from_le_bytes(take(input, 2)?.try_into().ok()?);
            let footprint = take(input, 1)?[0];
            let cost = u32::from_le_bytes(take(input, 4)?.try_into().ok()?);
            if face >= 6 || footprint & !15 != 0 || footprint == 0 {
                return None;
            }
            let list = faces.slots.entry((c[0], c[1], c[2], face)).or_default();
            if list.iter().any(|q| q.footprint & footprint != 0) {
                return None;
            }
            list.push(Part { kind, footprint, cost });
        }
        Some(faces)
    }
}
