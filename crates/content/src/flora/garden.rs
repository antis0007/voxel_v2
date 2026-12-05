use super::{
    B, DARK_LEAF, LEAF, Part, STEM, WOOD, hash, leaf, plant_root, post, shoot_direction, unit,
};
use glam::{IVec3, Vec3};
use std::f32::consts::TAU;

pub(super) fn petals(
    out: &mut Vec<Part>,
    center: Vec3,
    h: u32,
    reach: f32,
    lift: f32,
    color: [f32; 3],
) {
    for i in 0..5 {
        let direction = shoot_direction(h, TAU * i as f32 / 5.0);
        let tint = color.map(|c| c * (1.0 - 0.06 * (i % 2) as f32));
        leaf(
            out,
            center,
            center + direction * reach + Vec3::Y * lift,
            reach * 0.78,
            lift * 0.12,
            tint,
        );
    }
}

pub(super) fn tomato(out: &mut Vec<Part>, p: IVec3) {
    let h = hash(p, 0x70);
    let root = plant_root(h);
    out.push(post(root.x, root.z, 0.048, 0.0, 0.92, Some(WOOD)));
    for (i, y) in [0.30, 0.45, 0.61, 0.74].into_iter().enumerate() {
        let ray = shoot_direction(h, i as f32 * 2.4);
        let node = root + Vec3::Y * y;
        let tip = node + ray * 0.24 + Vec3::Y * 0.085;
        leaf(out, node, tip, 0.19, 0.024, LEAF);
        let fruit = node + ray * 0.14 - Vec3::Y * 0.10;
        leaf(out, node, fruit + Vec3::Y * 0.056, 0.018, 0.0, STEM);
        let red = 0.73 + (i % 3) as f32 * 0.06;
        out.push(post(
            fruit.x,
            fruit.z,
            0.14,
            fruit.y - 0.042,
            fruit.y + 0.057,
            Some([red, 0.16, 0.08]),
        ));
        out.push(post(
            fruit.x,
            fruit.z,
            0.105,
            fruit.y - 0.063,
            fruit.y - 0.037,
            Some([red * 0.88, 0.12, 0.065]),
        ));
    }
}

pub(super) fn greens(out: &mut Vec<Part>, p: IVec3, block: B) {
    let h = hash(p, 0x90);
    let root = plant_root(h);
    let (count, reach, height, width, color) = match block {
        B::Potato => (6, 0.30, 0.42, 0.19, DARK_LEAF),
        B::Onion => (5, 0.19, 0.69, 0.054, [0.35, 0.52, 0.29]),
        B::CarrotCrop => (6, 0.25, 0.54, 0.093, [0.32, 0.51, 0.20]),
        B::BeetCrop => (5, 0.29, 0.36, 0.17, [0.32, 0.47, 0.19]),
        B::Cabbage => (7, 0.36, 0.24, 0.24, [0.40, 0.57, 0.30]),
        _ => (3, 0.17, 0.21, 0.081, LEAF),
    };
    let bulb = match block {
        B::Onion => Some((0.19, 0.11, [0.78, 0.67, 0.48])),
        B::CarrotCrop => Some((0.10, 0.057, [0.75, 0.38, 0.12])),
        B::BeetCrop => Some((0.13, 0.076, [0.46, 0.16, 0.21])),
        B::Cabbage => Some((0.28, 0.25, [0.58, 0.66, 0.36])),
        _ => None,
    };
    if let Some((width, height, tint)) = bulb {
        out.push(post(root.x, root.z, width, 0.0, height * 0.82, Some(tint)));
        out.push(post(
            root.x,
            root.z,
            width * 0.77,
            height * 0.76,
            height,
            Some(tint.map(|c| c * 1.08)),
        ));
    } else {
        out.push(post(root.x, root.z, 0.047, 0.0, 0.068, Some(color)));
    }
    for i in 0..count {
        let seed = hash(p, 0x901 + i);
        let ray = shoot_direction(h, TAU * i as f32 / count as f32);
        let base = root + Vec3::Y * bulb.map_or(0.0, |(_, h, _)| h * 0.69);
        let extent = reach * (0.66 + 0.34 * unit(seed, 8));
        let tip = root + ray * extent + Vec3::Y * (height * (0.65 + 0.35 * unit(seed, 16)));
        let tint = color.map(|c| c * (0.87 + 0.23 * unit(seed, 24)));
        let fold = if block == B::Cabbage { 0.095 } else { 0.023 };
        leaf(out, base, tip, width, fold, tint);
        if block == B::CarrotCrop {
            let branch = base.lerp(tip, 0.49);
            leaf(
                out,
                branch,
                branch + ray * 0.07 + Vec3::Y * 0.087 + Vec3::Y.cross(ray) * 0.073,
                0.052,
                0.01,
                tint,
            );
        }
    }
    if block == B::Potato && h % 3 == 0 {
        let at = root + Vec3::Y * 0.46;
        out.push(post(root.x, root.z, 0.032, 0.0, at.y, Some(STEM)));
        petals(out, at, h, 0.059, 0.014, [0.76, 0.68, 0.78]);
    }
}

pub(super) fn wheat(out: &mut Vec<Part>, p: IVec3) {
    let h = hash(p, 0x71);
    for (i, (x, z)) in [(0.23, 0.24), (0.71, 0.27), (0.41, 0.55), (0.68, 0.73)]
        .into_iter()
        .enumerate()
    {
        let seed = hash(p, 0x710 + i as u32);
        let top = 0.75 + unit(seed, 16) * 0.19;
        let root = Vec3::new(x, 0.0, z);
        let gold = [0.70 + unit(seed, 8) * 0.12, 0.55, 0.26];
        out.push(post(x, z, 0.038, 0.0, top - 0.06, Some([0.56, 0.51, 0.27])));
        out.push(post(x, z, 0.085, top - 0.22, top - 0.045, Some(gold)));
        out.push(post(
            x,
            z,
            0.050,
            top - 0.074,
            top,
            Some(gold.map(|c| c * 1.12)),
        ));
        let node = root + Vec3::Y * (top * 0.45);
        let ray = shoot_direction(h, i as f32 * 2.4);
        leaf(
            out,
            node,
            node + ray * 0.17 + Vec3::Y * 0.15,
            0.052,
            0.024,
            [0.61, 0.56, 0.32],
        );
    }
}

pub(super) fn gourd(out: &mut Vec<Part>, p: IVec3) {
    let h = hash(p, 0x6d);
    let root = plant_root(h);
    out.push(post(root.x, root.z, 0.065, 0.0, 0.058, Some(STEM)));
    for i in 0..3 {
        let ray = shoot_direction(h, TAU * i as f32 / 3.0);
        let cross = Vec3::Y.cross(ray);
        let node = root + ray * 0.14 + Vec3::Y * 0.08;
        leaf(out, root, node, 0.038, 0.0, STEM);
        leaf(
            out,
            node,
            node + ray * 0.23 + Vec3::Y * 0.10,
            0.20,
            0.04,
            LEAF,
        );
        for side in [-1.0, 1.0] {
            leaf(
                out,
                node,
                node + ray * 0.092 + cross * (side * 0.124) + Vec3::Y * 0.043,
                0.092,
                0.018,
                DARK_LEAF,
            );
        }
    }
}

pub(super) fn sapling(out: &mut Vec<Part>, p: IVec3) {
    let h = hash(p, 0x53);
    let root = plant_root(h);
    out.push(post(root.x, root.z, 0.072, 0.0, 0.72, Some(WOOD)));
    for i in 0..5 {
        let ray = shoot_direction(h, i as f32 * 2.4);
        let y = 0.33 + i as f32 * 0.081;
        let node = root + Vec3::Y * y;
        let joint = node + ray * (0.12 - i as f32 * 0.012) + Vec3::Y * 0.09;
        leaf(out, node, joint, 0.032, 0.0, WOOD);
        leaf(
            out,
            joint,
            joint + ray * 0.14 + Vec3::Y * 0.095,
            0.19,
            0.034,
            LEAF,
        );
    }
}

pub(super) fn cane(out: &mut Vec<Part>, p: IVec3, block: B) {
    let h = hash(p, 0xca3e);
    let center = Vec3::new(0.5, 0.0, 0.5);
    if block == B::BambooShoot {
        out.push(post(0.5, 0.5, 0.15, 0.0, 0.31, Some([0.39, 0.42, 0.22])));
        out.push(post(0.5, 0.5, 0.096, 0.27, 0.48, Some([0.46, 0.51, 0.26])));
        for i in 0..4 {
            let node = center + Vec3::Y * (0.18 + i as f32 * 0.081);
            let ray = shoot_direction(h, i as f32 * 2.4);
            leaf(
                out,
                node,
                node + ray * 0.15 + Vec3::Y * 0.145,
                0.09,
                0.029,
                LEAF,
            );
        }
        return;
    }
    let height = if block == B::Sugarcane { 1.0 } else { 0.38 };
    out.push(post(0.5, 0.5, 0.104, 0.0, height, Some([0.40, 0.53, 0.24])));
    out.push(post(
        0.5,
        0.5,
        0.132,
        height * 0.34,
        height * 0.40,
        Some([0.49, 0.60, 0.29]),
    ));
    for (i, y) in [0.37, 0.62, 0.81].into_iter().enumerate() {
        let ray = shoot_direction(h, i as f32 * 2.4);
        let node = center + Vec3::Y * (height * y);
        leaf(
            out,
            node,
            node + ray * (0.18 + height * 0.17) + Vec3::Y * (height * 0.15),
            0.091,
            0.06 * height,
            LEAF,
        );
    }
}
