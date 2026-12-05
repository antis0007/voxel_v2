//! Short FNV-64 checksums for comparing host and client state in logs.
use glam::IVec3;

const OFFSET: u64 = 0xcbf29ce484222325;
const PRIME: u64 = 0x100000001b3;

fn feed(h: &mut u64, bytes: &[u8]) {
    for b in bytes {
        *h ^= *b as u64;
        *h = h.wrapping_mul(PRIME);
    }
}

/// Order-independent digest of edited chunks: sorted coordinates then cells.
pub fn terrain_digest<'a>(edited: impl Iterator<Item = (IVec3, &'a [u16])>) -> u64 {
    let mut v: Vec<(IVec3, &[u16])> = edited.collect();
    v.sort_by_key(|(c, _)| (c.x, c.y, c.z));
    let mut h = OFFSET;
    for (c, cells) in v {
        for n in [c.x, c.y, c.z] { feed(&mut h, &n.to_le_bytes()); }
        feed(&mut h, &(cells.len() as u64).to_le_bytes());
        for cell in cells { feed(&mut h, &cell.to_le_bytes()); }
    }
    h
}

/// Digest of the serialized gameplay image (before compression).
pub fn gameplay_digest(bytes: &[u8]) -> u64 {
    let mut h = OFFSET;
    feed(&mut h, bytes);
    h
}

/// The log line printed by host and client.
pub fn digest_line(tick: u64, terrain: u64, gameplay: u64) -> String {
    format!("digest tick={tick} terrain={terrain:016x} gameplay={gameplay:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn order_and_cell_change() {
        let (a, b) = (vec![1u16, 2], vec![3u16]);
        let x = terrain_digest([(IVec3::new(0, 0, 1), &a[..]), (IVec3::new(2, 0, 0), &b[..])].into_iter());
        let y = terrain_digest([(IVec3::new(2, 0, 0), &b[..]), (IVec3::new(0, 0, 1), &a[..])].into_iter());
        assert_eq!(x, y);
        let a2 = vec![1u16, 9];
        let z = terrain_digest([(IVec3::new(0, 0, 1), &a2[..]), (IVec3::new(2, 0, 0), &b[..])].into_iter());
        assert_ne!(x, z);
    }
}
