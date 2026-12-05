use super::{
    B, DARK_LEAF, LEAF, Part, STEM, WOOD, folded, garden, hash, leaf, plant_root, post,
    shoot_direction, unit,
};
use glam::{IVec3, Vec3};
use std::f32::consts::TAU;

pub(super) fn submerged(out: &mut Vec<Part>, p: IVec3, block: B) {
    let h = hash(p, 0x5e);
    if block == B::Kelp {
        // The central stipe meets the one above and below in a kelp column.
        let green = [0.25, 0.37, 0.16];
        out.push(post(0.5, 0.5, 0.054, 0.0, 1.0, Some(DARK_LEAF)));
        for (i, y) in [0.12, 0.30, 0.49, 0.68].into_iter().enumerate() {
            let ray = shoot_direction(h, i as f32 * 2.4);
            let node = Vec3::new(0.5, y, 0.5);
            let tip =
                node + ray * (0.26 + unit(hash(p, 0xca1 + i as u32), 8) * 0.11) + Vec3::Y * 0.21;
            leaf(
                out,
                node,
                tip,
                0.16,
                0.06,
                green.map(|c| c * (0.95 + y * 0.3)),
            );
        }
    } else {
        let root = plant_root(h);
        let (count, height, reach, width) = if block == B::Seagrass {
            (6, 0.86, 0.31, 0.069)
        } else {
            (3, 0.32, 0.18, 0.064)
        };
        for i in 0..count {
            let ray = shoot_direction(h, i as f32 * 2.4);
            let seed = hash(p, 0x5e1 + i);
            let tip = root
                + ray * (reach * unit(seed, 8))
                + Vec3::Y * (height * (0.54 + 0.46 * unit(seed, 16)));
            leaf(
                out,
                root,
                tip,
                width,
                0.09 * height,
                LEAF.map(|c| c * (0.85 + unit(seed, 24) * 0.2)),
            );
        }
    }
}

pub(super) fn reeds(out: &mut Vec<Part>, p: IVec3, block: B) {
    let h = hash(p, 0xca);
    let (count, min_height, variation, head, stem) = match block {
        B::Cattail => (3, 1.36, 0.40, [0.40, 0.27, 0.15], STEM),
        B::RiceCrop => (5, 1.11, 0.36, [0.68, 0.61, 0.31], [0.40, 0.55, 0.27]),
        _ => (4, 0.67, 0.31, [0.72, 0.60, 0.35], [0.52, 0.55, 0.30]),
    };
    let root = plant_root(h);
    for i in 0..count {
        let seed = hash(p, 0xca2 + i);
        let ray = shoot_direction(h, TAU * i as f32 / count as f32);
        let at = root + ray * (0.09 + unit(seed, 8) * 0.10);
        let y = min_height + unit(seed, 16) * variation;
        out.push(post(at.x, at.z, 0.034, 0.0, y, Some(stem)));
        let node = at + Vec3::Y * (y * 0.28);
        leaf(
            out,
            node,
            node + ray * 0.19 + Vec3::Y * (y * 0.45),
            0.078,
            0.053,
            LEAF,
        );
        if block == B::Cattail {
            out.push(post(at.x, at.z, 0.082, y - 0.29, y - 0.066, Some(head)));
        } else {
            let start = at + Vec3::Y * (y - 0.17);
            let grain = start + ray * 0.12 + Vec3::Y * 0.09;
            leaf(out, start, grain, 0.048, 0.036, head);
            leaf(
                out,
                grain,
                grain + ray * 0.058 - Vec3::Y * 0.034,
                0.038,
                0.009,
                head,
            );
        }
    }
}

pub(super) fn lily(out: &mut Vec<Part>, p: IVec3) {
    let h = hash(p, 0x11);
    let center = Vec3::new(0.5, 0.023, 0.5);
    let step = TAU / 8.0;
    let rim = |angle, radius| center + shoot_direction(h, angle) * radius + Vec3::Y * 0.024;
    // The missing eighth sector is the cleft; the other facets share their edges.
    for i in 0..7 {
        let angle = i as f32 * step;
        folded(
            out,
            [
                center,
                rim(angle, 0.36),
                rim(angle + step * 0.5, 0.20),
                rim(angle + step, 0.36),
                rim(angle + step * 0.5, 0.38),
            ],
            if i % 2 == 0 { LEAF } else { [0.22, 0.40, 0.16] },
        );
    }
    if h % 3 == 0 {
        let flower = center + Vec3::Y * 0.041;
        out.push(post(
            center.x,
            center.z,
            0.086,
            center.y,
            flower.y + 0.023,
            Some([0.88, 0.69, 0.50]),
        ));
        garden::petals(out, flower, h, 0.12, 0.07, [0.93, 0.78, 0.86]);
    }
}

pub(super) fn mangrove(out: &mut Vec<Part>, p: IVec3, block: B) {
    let h = hash(IVec3::new(p.x, 0, p.z), 0x40);
    let root = plant_root(h);
    if block == B::MangrovePropagule {
        let tip = root + Vec3::Y * 0.61;
        out.push(post(
            root.x,
            root.z,
            0.061,
            0.0,
            tip.y,
            Some([0.40, 0.48, 0.22]),
        ));
        for i in 0..3 {
            let ray = shoot_direction(h, i as f32 * 2.4);
            let node = tip - Vec3::Y * (0.11 - 0.036 * i as f32);
            leaf(
                out,
                node,
                node + ray * 0.22 + Vec3::Y * 0.10,
                0.123,
                0.036,
                LEAF,
            );
        }
    } else {
        out.push(post(root.x, root.z, 0.14, 0.0, 1.0, Some(WOOD)));
        for i in 0..3 {
            let ray = shoot_direction(h, TAU * i as f32 / 3.0);
            let node = root + Vec3::Y * (0.72 + 0.1 * i as f32);
            let knee = root + ray * 0.22 + Vec3::Y * 0.31;
            let toe = root + ray * 0.33;
            // Two intersecting folded faces keep these roots visible edge-on.
            for (a, b, width) in [(node, knee, 0.12), (knee, toe, 0.083)] {
                leaf(out, a, b, width, 0.0, WOOD);
                let mid = a.lerp(b, 0.45);
                let across = Vec3::Y.cross(ray) * (width * 0.13);
                let across_normal =
                    ray.cross(b - a).cross(b - a).normalize_or(Vec3::Y) * (width * 0.43);
                folded(
                    out,
                    [a, mid - across_normal, mid + across, mid + across_normal, b],
                    [0.37, 0.27, 0.18],
                );
            }
        }
    }
}
