//! Whole-brick palette encoding, used for resends and assembly baselines.
use super::BRICK_CELLS;
use crate::wire::{Reader, WireError, put_u64};

/// Whole-brick form for resends: a palette, then (palette index, run length) pairs.
pub fn write_brick(cells: &[u32; BRICK_CELLS], out: &mut Vec<u8>) {
    let mut palette: Vec<u32> = Vec::new();
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for &value in cells {
        let slot = palette.iter().position(|&p| p == value).unwrap_or_else(|| {
            palette.push(value);
            palette.len() - 1
        });
        match runs.last_mut() {
            Some((s, n)) if *s == slot => *n += 1,
            _ => runs.push((slot, 1)),
        }
    }
    put_u64(out, palette.len() as u64);
    palette.iter().for_each(|&p| put_u64(out, u64::from(p)));
    put_u64(out, runs.len() as u64);
    for (slot, n) in runs {
        put_u64(out, slot as u64);
        put_u64(out, n as u64);
    }
}

pub fn read_brick(bytes: &[u8]) -> Result<[u32; BRICK_CELLS], WireError> {
    let mut r = Reader::new(bytes);
    let size = r.u64()?;
    if size == 0 || size > BRICK_CELLS as u64 {
        return Err(WireError("palette size"));
    }
    let palette = (0..size).map(|_| r.u32()).collect::<Result<Vec<_>, _>>()?;
    let mut cells = [0u32; BRICK_CELLS];
    let mut at = 0usize;
    for _ in 0..r.u64()? {
        let value = *palette.get(r.u64()? as usize).ok_or(WireError("palette index"))?;
        let n = r.u64()? as usize;
        let end = at.checked_add(n).filter(|&e| e <= BRICK_CELLS && n > 0).ok_or(WireError("run length"))?;
        cells[at..end].fill(value);
        at = end;
    }
    if at != BRICK_CELLS || !r.done() {
        return Err(WireError("brick length"));
    }
    Ok(cells)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn next(s: &mut u64) -> u64 {
        *s = s.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *s;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    #[test]
    fn read_brick_survives_seeded_mutations_truncations_and_garbage() {
        let mut cells = [0u32; BRICK_CELLS];
        cells[3] = 7;
        cells[100] = 9;
        let mut bytes = Vec::new();
        write_brick(&cells, &mut bytes);
        assert_eq!(read_brick(&bytes).ok(), Some(cells));
        let mut s = 0xB41C_u64;
        for cut in 0..bytes.len() {
            assert!(read_brick(&bytes[..cut]).is_err());
        }
        for _ in 0..2000 {
            let mut m = bytes.clone();
            for _ in 0..=(next(&mut s) % 4) {
                let i = next(&mut s) as usize % m.len();
                m[i] = next(&mut s) as u8;
            }
            let _ = read_brick(&m);
        }
        for _ in 0..500 {
            let n = next(&mut s) as usize % 96;
            let g: Vec<u8> = (0..n).map(|_| next(&mut s) as u8).collect();
            let _ = read_brick(&g);
        }
    }
}
