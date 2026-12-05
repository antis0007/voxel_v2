//! Shared subworld header: pocket rooms, dimensions, storage regions and packed
//! machines carry one record with owner, parent link and constants key.
//! Pure data plus byte encode/decode; not yet written into the world save.
#![allow(dead_code)]

use glam::IVec3;

pub const MAX_DEPTH: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubworldKind {
    Dimension,
    PocketRoom,
    StorageRegion,
    PackedMachine,
}

impl SubworldKind {
    fn code(self) -> u8 {
        match self {
            Self::Dimension => 0,
            Self::PocketRoom => 1,
            Self::StorageRegion => 2,
            Self::PackedMachine => 3,
        }
    }
    fn from_code(c: u8) -> Option<Self> {
        Some(match c {
            0 => Self::Dimension,
            1 => Self::PocketRoom,
            2 => Self::StorageRegion,
            3 => Self::PackedMachine,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubworldHeader {
    /// 0 is reserved for the root world.
    pub id: u32,
    pub kind: SubworldKind,
    pub owner: u64,
    pub parent: Option<(u32, IVec3)>,
    pub constants: String,
    pub link_freq: Option<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct Subworlds {
    pub list: Vec<SubworldHeader>,
    next_id: u32,
}

impl Subworlds {
    fn depth(&self, mut id: u32) -> Option<usize> {
        let mut d = 0;
        while id != 0 {
            let h = self.list.iter().find(|h| h.id == id)?;
            d += 1;
            if d > MAX_DEPTH + 1 {
                return None;
            }
            id = h.parent.map_or(0, |p| p.0);
        }
        Some(d)
    }

    /// Creates a header; rejects unknown parents and chains deeper than `MAX_DEPTH`.
    /// A child with no explicit owner (`None`) inherits the parent's owner.
    pub fn create(
        &mut self, kind: SubworldKind, parent: Option<(u32, IVec3)>, owner: Option<u64>, constants: &str,
    ) -> Option<u32> {
        let mut inherited = 0;
        if let Some((pid, _)) = parent {
            if pid != 0 {
                if self.depth(pid)? >= MAX_DEPTH {
                    return None;
                }
                inherited = self.list.iter().find(|h| h.id == pid)?.owner;
            }
        }
        self.next_id += 1;
        let id = self.next_id;
        self.list.push(SubworldHeader {
            id,
            kind,
            owner: owner.unwrap_or(inherited),
            parent,
            constants: constants.to_string(),
            link_freq: None,
        });
        self.list.sort_by_key(|h| h.id);
        Some(id)
    }

    /// Places a pocket room inside a shell at `port` of `parent`: depth and the
    /// parent's block budget are checked; returns (new id, parent budget left).
    pub fn create_pocket_room(
        &mut self, parent: u32, port: IVec3, owner: Option<u64>, parent_budget: u32, child_cost: u32,
    ) -> Option<(u32, u32)> {
        let depth = if parent == 0 { 0 } else { self.depth(parent)? };
        let left = crate::world::factory::portable::pocket_nest_budget(
            depth as u8, MAX_DEPTH as u8, parent_budget, child_cost,
        )?;
        let id = self.create(SubworldKind::PocketRoom, Some((parent, port)), owner, "pocket")?;
        Some((id, left))
    }

    /// Reparents headers with a missing parent or a cycle to root; returns how many.
    pub fn validate(&mut self) -> usize {
        let ids: Vec<u32> = self.list.iter().map(|h| h.id).collect();
        let bad: Vec<u32> = ids.iter().copied().filter(|&i| self.depth(i).is_none()).collect();
        for h in self.list.iter_mut().filter(|h| bad.contains(&h.id)) {
            h.parent = None;
        }
        bad.len()
    }

    /// Transfer/admission rule: same owner or a shared link frequency.
    pub fn admits(&self, a: u32, b: u32) -> bool {
        let find = |i: u32| self.list.iter().find(|h| h.id == i);
        match (find(a), find(b)) {
            (Some(x), Some(y)) => x.owner == y.owner || (x.link_freq.is_some() && x.link_freq == y.link_freq),
            _ => false,
        }
    }

    pub fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.next_id.to_le_bytes());
        out.extend_from_slice(&(self.list.len() as u32).to_le_bytes());
        for h in &self.list {
            out.extend_from_slice(&h.id.to_le_bytes());
            out.push(h.kind.code());
            out.extend_from_slice(&h.owner.to_le_bytes());
            match h.parent {
                Some((id, a)) => {
                    out.push(1);
                    out.extend_from_slice(&id.to_le_bytes());
                    for v in [a.x, a.y, a.z] {
                        out.extend_from_slice(&v.to_le_bytes());
                    }
                }
                None => out.push(0),
            }
            out.extend_from_slice(&(h.constants.len() as u32).to_le_bytes());
            out.extend_from_slice(h.constants.as_bytes());
            match h.link_freq {
                Some(f) => {
                    out.push(1);
                    out.extend_from_slice(&f.to_le_bytes());
                }
                None => out.push(0),
            }
        }
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        let mut p = 0usize;
        let mut take = |n: usize| -> Option<&[u8]> {
            let s = b.get(p..p.checked_add(n)?)?;
            p += n;
            Some(s)
        };
        let u32_of = |s: &[u8]| u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
        let next_id = u32_of(take(4)?);
        let n = u32_of(take(4)?) as usize;
        let mut list = Vec::new();
        for _ in 0..n.min(1 << 16) {
            let id = u32_of(take(4)?);
            let kind = SubworldKind::from_code(take(1)?[0])?;
            let mut o = [0u8; 8];
            o.copy_from_slice(take(8)?);
            let parent = if take(1)?[0] == 1 {
                let pid = u32_of(take(4)?);
                let x = u32_of(take(4)?) as i32;
                let y = u32_of(take(4)?) as i32;
                let z = u32_of(take(4)?) as i32;
                Some((pid, IVec3::new(x, y, z)))
            } else {
                None
            };
            let len = u32_of(take(4)?) as usize;
            let constants = String::from_utf8(take(len)?.to_vec()).ok()?;
            let link_freq = if take(1)?[0] == 1 { Some(u32_of(take(4)?)) } else { None };
            list.push(SubworldHeader { id, kind, owner: u64::from_le_bytes(o), parent, constants, link_freq });
        }
        list.sort_by_key(|h| h.id);
        Some(Self { list, next_id })
    }
}
