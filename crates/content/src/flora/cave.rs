use super::{B, LEAF, Part, STEM, garden, hash, leaf, plant_root, post, shoot_direction, unit};
use glam::{IVec3, Vec3};
use std::f32::consts::TAU;

pub(super) fn vines(out: &mut Vec<Part>, p: IVec3, ripe: bool) {
    let column = IVec3::new(p.x, 0, p.z);
    for i in 0..3 {
        let h = hash(column, i);
        let x = 0.24 + i as f32 * 0.26 + (unit(h, 0) - 0.5) * 0.09;
        let z = 0.32 + unit(h, 8) * 0.36;
        out.push(post(x, z, 0.032, 0.0, 1.0, Some(STEM)));
        for (j, y) in [0.24, 0.52, 0.80].into_iter().enumerate() {
            let node = Vec3::new(x, y + (unit(h, 16) - 0.5) * 0.13, z);
            let ray = shoot_direction(h, j as f32 * 2.4);
            let tip = node + ray * 0.143 - Vec3::Y * 0.085;
            leaf(
                out,
                node,
                tip,
                0.114,
                0.018,
                LEAF.map(|c| c * (0.90 + 0.10 * j as f32)),
            );
            if ripe && (j == 1 || j == 2 && i == 1) {
                let berry = node + ray * 0.067 - Vec3::Y * 0.098;
                leaf(out, node, berry + Vec3::Y * 0.036, 0.014, 0.0, STEM);
                out.push(post(
                    berry.x,
                    berry.z,
                    0.083,
                    berry.y - 0.033,
                    berry.y + 0.042,
                    Some([1.0, 0.70, 0.22]),
                ));
            }
        }
    }
}

pub(super) fn dripleaf(out: &mut Vec<Part>, p: IVec3) {
    let h = hash(p, 0xd1);
    let root = plant_root(h);
    let ray = shoot_direction(h, 0.0);
    let crown = root + Vec3::Y * (0.72 + unit(h, 16) * 0.09);
    out.push(post(
        root.x,
        root.z,
        0.062,
        0.0,
        crown.y + 0.048,
        Some(STEM),
    ));
    leaf(
        out,
        crown - ray * 0.16,
        crown + ray * 0.35 - Vec3::Y * 0.027,
        0.51,
        0.033,
        [0.29, 0.52, 0.26],
    );
    let node = root + Vec3::Y * 0.31;
    leaf(
        out,
        node,
        node - ray * 0.27 + Vec3::Y * 0.21,
        0.24,
        0.025,
        LEAF,
    );
}

pub(super) fn flower(out: &mut Vec<Part>, p: IVec3, block: B) {
    let h = hash(p, block as u32);
    let root = plant_root(h);
    if block == B::SporeBlossom {
        let center = root + Vec3::Y * 0.855;
        out.push(post(root.x, root.z, 0.082, center.y, 1.0, Some(STEM)));
        for i in 0..3 {
            let ray = shoot_direction(h, TAU * i as f32 / 3.0);
            leaf(
                out,
                center + Vec3::Y * 0.05,
                center + ray * 0.16 + Vec3::Y * 0.09,
                0.108,
                0.018,
                LEAF,
            );
        }
        garden::petals(out, center, h, 0.24, -0.117, [0.67, 0.39, 0.58]);
        out.push(post(
            center.x,
            center.z,
            0.085,
            0.735,
            center.y + 0.01,
            Some([0.96, 0.82, 0.86]),
        ));
        return;
    }
    let (y, reach, lift, tint, heart) = if block == B::CollectorFlower {
        (0.52, 0.23, 0.16, [0.75, 0.59, 0.24], [0.88, 0.43, 0.15])
    } else {
        (0.62, 0.22, 0.045, [0.34, 0.65, 0.87], [0.86, 0.94, 1.0])
    };
    let center = root + Vec3::Y * y;
    out.push(post(root.x, root.z, 0.040, 0.0, y + 0.01, Some(STEM)));
    for i in 0..2 {
        let node = root + Vec3::Y * (0.14 + 0.13 * i as f32);
        let ray = shoot_direction(h, i as f32 * 2.7);
        leaf(
            out,
            node,
            node + ray * 0.22 + Vec3::Y * 0.135,
            0.11,
            0.034,
            LEAF,
        );
    }
    garden::petals(out, center, h, reach, lift, tint);
    out.push(post(
        center.x,
        center.z,
        0.094,
        y - 0.012,
        y + 0.096,
        Some(heart),
    ));
}

pub(super) fn fern(out: &mut Vec<Part>, p: IVec3) {
    let h = hash(p, 0x1f);
    let root = plant_root(h);
    let iron = [0.49, 0.35, 0.26];
    out.push(post(root.x, root.z, 0.05, 0.0, 0.095, Some(iron)));
    for i in 0..4 {
        let seed = hash(p, 0x1f0 + i);
        let ray = shoot_direction(h, TAU * i as f32 / 4.0);
        let knee = root + ray * 0.12 + Vec3::Y * (0.39 + unit(seed, 8) * 0.16);
        let end = knee + ray * 0.19 - Vec3::Y * (0.024 + unit(seed, 16) * 0.07);
        leaf(out, root, knee, 0.028, 0.02, iron);
        leaf(out, knee, end, 0.078, 0.022, iron);
        let cross = Vec3::Y.cross(ray);
        for t in [0.53, 0.87] {
            let node = root.lerp(knee, t);
            for side in [-1.0, 1.0] {
                leaf(
                    out,
                    node,
                    node + ray * 0.081 + cross * (side * 0.083) + Vec3::Y * 0.053,
                    0.054,
                    0.019,
                    [0.39, 0.43, 0.27],
                );
            }
        }
    }
}
