use super::{Part, hash, part, post};
use glam::{IVec3, Vec3};

const SIDES: [IVec3; 4] = [IVec3::Z, IVec3::X, IVec3::NEG_Z, IVec3::NEG_X];

/// Each cell shares the same ribs with its column. Only the last cell narrows
/// into a crown, including when its neighbour lies across a chunk boundary.
pub(super) fn build(out: &mut Vec<Part>, p: IVec3, capped: bool) {
    let seed = hash(IVec3::new(p.x, 0, p.z), 0xcc);
    let tint = (seed >> 16 & 15) as f32 * 0.009 + 0.94;
    let green = |factor| [0.26, 0.47, 0.23].map(|c| c * factor * tint);
    let shoulder = if capped { 0.83 } else { 1.0 };
    out.push(post(
        0.5,
        0.5,
        0.35,
        0.0,
        if capped { 0.91 } else { 1.0 },
        Some(green(0.90)),
    ));
    if capped {
        out.push(post(0.5, 0.5, 0.27, 0.88, 0.956, Some(green(1.05))));
        out.push(post(0.5, 0.5, 0.18, 0.93, 0.976, Some(green(1.13))));
    }

    let mut face_box = |side, lo, hi, color| {
        let a = crate::thin::turn(Vec3::from_array(lo), side);
        let b = crate::thin::turn(Vec3::from_array(hi), side);
        out.push(part(a.min(b).to_array(), a.max(b).to_array(), Some(color)));
    };
    for (i, side) in SIDES.into_iter().enumerate() {
        // Two ribs flank a shadowed groove. The raised edge catches sun even
        // at a distance, while small areoles give the column scale close up.
        let light = 1.03 + 0.06 * (i % 2) as f32;
        face_box(
            side,
            [0.358, 0.0, 0.664],
            [0.464, shoulder, 0.736],
            green(light),
        );
        face_box(
            side,
            [0.541, 0.0, 0.657],
            [0.650, shoulder, 0.727],
            green(light - 0.10),
        );
        for (x, y, z) in [(0.417, 0.23, 0.736), (0.584, 0.59, 0.727)] {
            let y = y + (i % 2) as f32 * 0.075;
            face_box(
                side,
                [x - 0.012, y, z - 0.006],
                [x + 0.012, y + 0.029, z + 0.013],
                [0.58, 0.57, 0.36],
            );
        }
    }

    if seed % 4 != 0 && (capped || p.y.rem_euclid(3) == 0) {
        let primary = (seed >> 8) as usize % SIDES.len();
        let count = if seed & 8 == 0 { 2 } else { 1 };
        for i in 0..count {
            let side = SIDES[(primary + 2 * i) % SIDES.len()];
            let y = if i == 0 { 0.30 } else { 0.47 };
            let tip = if i == 0 { 0.79 } else { 0.91 };
            face_box(
                side,
                [0.414, y, 0.635],
                [0.586, y + 0.15, 0.914],
                green(0.95),
            );
            face_box(
                side,
                [0.424, y + 0.073, 0.790],
                [0.574, tip, 0.969],
                green(1.04),
            );
            face_box(
                side,
                [0.452, tip - 0.034, 0.825],
                [0.550, tip + 0.050, 0.935],
                green(1.14),
            );
            face_box(
                side,
                [0.449, y + 0.125, 0.957],
                [0.478, tip - 0.042, 0.981],
                green(1.24),
            );
        }
    }
}
