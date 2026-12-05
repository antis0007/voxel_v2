//! Shared field emitter: shape, filter and divisor with a deterministic per-tick quota.
#![allow(dead_code)]

use engine_core::time::UnitBudget;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FieldShape {
    Sphere(f32),
    Box([f32; 3]),
    /// Y-axis tube: (radius, half length); shell walls only.
    Tube(f32, f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldFilter {
    All,
    Entities,
    Blocks,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FieldEmitter {
    pub shape: FieldShape,
    pub filter: FieldFilter,
    pub divisor: u32,
    pub op: FieldOp,
    pub cost_per_hit: u32,
}

/// Plane operation applied to each admitted target (runtime only).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FieldOp {
    Temperature(i32),
    Light(u8),
    Mana(i32),
    Recovery(u32),
    /// Pull toward the emitter (strength per hit).
    Attract(u32),
    /// Push away from the emitter.
    Repel(u32),
    /// Sonic stress on blocks/entities.
    Sonic(u32),
    /// Breaching damage against block hardness.
    Breach(u32),
}

/// Velocity impulse for a hit at `offset` (from emitter); Attract/Repel only, else zero.
pub fn impulse(op: FieldOp, offset: [f32; 3]) -> [f32; 3] {
    let len = (offset[0] * offset[0] + offset[1] * offset[1] + offset[2] * offset[2]).sqrt();
    if len <= f32::EPSILON {
        return [0.0; 3];
    }
    let k = match op {
        FieldOp::Attract(s) => -(s as f32),
        FieldOp::Repel(s) => s as f32,
        _ => return [0.0; 3],
    } / len;
    [offset[0] * k, offset[1] * k, offset[2] * k]
}

/// Whether a block of `hardness` breaks under a Breach/Sonic op (Sonic at half strength).
pub fn breaks_block(op: FieldOp, hardness: u32) -> bool {
    match op {
        FieldOp::Breach(s) => s >= hardness,
        FieldOp::Sonic(s) => s / 2 >= hardness,
        _ => false,
    }
}

/// Admitted (index, op) pairs: all ops share `evaluate` shape, filter, divisor and budget.
pub fn admit(
    e: &FieldEmitter,
    tick: u64,
    budget: UnitBudget,
    candidates: &[Candidate],
) -> Vec<(usize, FieldOp)> {
    evaluate(e, tick, budget, candidates).into_iter().map(|i| (i, e.op)).collect()
}

/// A candidate target: offset from the emitter and whether it is an entity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Candidate {
    pub offset: [f32; 3],
    pub is_entity: bool,
}

impl FieldEmitter {
    fn contains(&self, o: [f32; 3]) -> bool {
        match self.shape {
            FieldShape::Sphere(r) => o[0] * o[0] + o[1] * o[1] + o[2] * o[2] <= r * r,
            FieldShape::Tube(r, h) => o[0] * o[0] + o[2] * o[2] <= r * r && o[1].abs() <= h,
            FieldShape::Box(h) => (0..3).all(|i| o[i].abs() <= h[i]),
        }
    }
}

/// Seeded resonance node candidate for a world cell (distinct from the aura path).
/// Returns a strength 1..=255 when the cell hosts a candidate, else None. Fixed hash, no clock.
pub fn node_candidate(seed: u64, cell: [i32; 3], one_in: u32) -> Option<u8> {
    let mut h = seed ^ 0x7C4_0DE5_u64;
    for c in cell {
        h = (h ^ (c as u32 as u64)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        h ^= h >> 29;
    }
    if one_in == 0 || (h >> 8) % one_in as u64 != 0 { return None; }
    Some(((h & 0xFF) as u8).max(1))
}

/// Shield field survival: it holds only while powered and no breach damage reaches its strength.
/// Returns remaining strength, or None when the field collapses (unpowered or breached).
pub fn beam_lap(energy: u32, ring_len: u32, cost_per_lap: u32, lap_cap: u32, magnet_powered: bool) -> (u32, u32) {
    // Ring accelerator: powered laps, capped. Returns (laps run, energy left).
    if !magnet_powered || ring_len == 0 || cost_per_lap == 0 {
        return (0, energy);
    }
    let laps = (energy / cost_per_lap).min(lap_cap);
    (laps, energy - laps * cost_per_lap)
}

pub fn shield_survival(strength: u32, powered: bool, breach_damage: u32) -> Option<u32> {
    if !powered || breach_damage >= strength {
        return None;
    }
    Some(strength - breach_damage)
}

fn column_half(r2: i64, x: i64, y: i64) -> i64 {
    let rem = r2 - x * x - y * y;
    if rem < 0 {
        return -1;
    }
    let mut z = (rem as f64).sqrt() as i64;
    while z * z > rem {
        z -= 1;
    }
    while (z + 1) * (z + 1) <= rem {
        z += 1;
    }
    z
}

/// Appends integer shell offsets of `shape`, one per budget unit; false when the budget ran out.
/// Work is bounded by surface cells, never the enclosed volume.
pub fn surface_cells(shape: FieldShape, out: &mut Vec<[i32; 3]>, budget: UnitBudget) -> bool {
    let start = out.len();
    let mut push = |out: &mut Vec<[i32; 3]>, c: [i32; 3]| -> bool {
        if !budget.has_units(out.len() - start) {
            return false;
        }
        out.push(c);
        true
    };
    match shape {
        FieldShape::Sphere(r) => {
            let ri = r.max(0.0).floor() as i64;
            let r2 = (r.max(0.0) as f64 * r.max(0.0) as f64).floor() as i64;
            for x in -ri..=ri {
                for y in -ri..=ri {
                    let zm = column_half(r2, x, y);
                    if zm < 0 {
                        continue;
                    }
                    let m = [(1, 0), (-1, 0), (0, 1), (0, -1)]
                        .iter()
                        .map(|(dx, dy)| column_half(r2, x + dx, y + dy))
                        .min()
                        .unwrap_or(-1);
                    let lo = (m + 1).max(0).min(zm);
                    for z in lo..=zm {
                        if !push(out, [x as i32, y as i32, z as i32]) {
                            return false;
                        }
                        if z != 0 && !push(out, [x as i32, y as i32, -z as i32]) {
                            return false;
                        }
                    }
                }
            }
        }
        FieldShape::Tube(r, half) => {
            let ri = r.max(0.0).floor() as i64;
            let r2 = (r.max(0.0) as f64 * r.max(0.0) as f64).floor() as i64;
            let hl = half.max(0.0) as i32;
            for x in -ri..=ri {
                let ym = column_half(r2, x, 0);
                if ym < 0 {
                    continue;
                }
                let m = [(1, 0), (-1, 0)]
                    .iter()
                    .map(|(dx, _)| column_half(r2, x + dx, 0))
                    .min()
                    .unwrap_or(-1);
                let lo = (m + 1).max(0).min(ym);
                for z in lo..=ym {
                    for s in [1i64, -1] {
                        if z == 0 && s == -1 {
                            continue;
                        }
                        for y in -hl..=hl {
                            if !push(out, [x as i32, y, (z * s) as i32]) {
                                return false;
                            }
                        }
                    }
                }
            }
        }
        FieldShape::Box(h) => {
            let n = [h[0].max(0.0) as i32, h[1].max(0.0) as i32, h[2].max(0.0) as i32];
            for x in -n[0]..=n[0] {
                for y in -n[1]..=n[1] {
                    if x.abs() == n[0] || y.abs() == n[1] {
                        for z in -n[2]..=n[2] {
                            if !push(out, [x, y, z]) {
                                return false;
                            }
                        }
                    } else {
                        if !push(out, [x, y, -n[2]]) {
                            return false;
                        }
                        if n[2] != 0 && !push(out, [x, y, n[2]]) {
                            return false;
                        }
                    }
                }
            }
        }
    }
    true
}

/// Indices of candidates hit this tick; each candidate read spends one unit of `budget`.
pub fn evaluate(
    e: &FieldEmitter,
    tick: u64,
    budget: UnitBudget,
    candidates: &[Candidate],
) -> Vec<usize> {
    let mut out = Vec::new();
    if e.divisor == 0 || tick % u64::from(e.divisor) != 0 {
        return out;
    }
    for (spent, c) in candidates.iter().enumerate() {
        if !budget.has_units(spent) {
            break;
        }
        let ok = match e.filter {
            FieldFilter::All => true,
            FieldFilter::Entities => c.is_entity,
            FieldFilter::Blocks => !c.is_entity,
        };
        if ok && e.contains(c.offset) {
            out.push(spent);
        }
    }
    out
}
