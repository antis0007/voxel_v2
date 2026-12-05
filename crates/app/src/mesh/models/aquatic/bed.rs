use super::{Model, block, wet};
use crate::render::ChunkCache;
use crate::world::BlockId;
use engine_worldgen::hash2;
use glam::{IVec3, Vec3};
use std::f32::consts::TAU;

const PATCH_SPACING: f32 = 4.0;

pub(super) fn draw(
    mesh: &mut Model,
    chunks: &ChunkCache,
    eye: Vec3,
    scale: f32,
    seed: u32,
    time: f32,
    sea: f32,
) {
    let patch = (eye / PATCH_SPACING).floor().as_ivec3();
    let eye_y = (eye.y / scale).floor() as i32;
    let steps = (7.5 / scale).ceil() as i32;
    let sea_cell = (sea / scale).round() as i32 - 1;
    for dz in -2..=2 {
        for dx in -2..=2 {
            let (x, z) = (patch.x + dx, patch.z + dz);
            let sample = |salt| hash2(x, z, seed ^ salt);
            let density = sample(0x40);
            if density < 0.23 {
                continue;
            }
            let anchor = Vec3::new(
                (x as f32 + 0.15 + density * 0.66) * PATCH_SPACING,
                0.0,
                (z as f32 + 0.15 + sample(0x53) * 0.66) * PATCH_SPACING,
            );
            let Some((at, material)) = floor(chunks, anchor, eye_y, scale, steps) else {
                continue;
            };
            let distance = at.distance_squared(eye);
            if distance > 11.0 * 11.0 {
                continue;
            }
            let phase = sample(0x17) * TAU;
            let heading = Vec3::new(phase.cos(), 0.0, phase.sin());
            let across = heading.cross(Vec3::Y);
            let source = material.color((at / scale).floor().as_ivec3() - IVec3::Y);
            let rock = source.map(|c| 0.25 + c * 0.51);
            let sand = matches!(material, BlockId::Sand | BlockId::Mud | BlockId::Clay);
            let marine = at.y < sea && at.y > sea - 24.0 && {
                let mut surface = (at / scale).floor().as_ivec3();
                surface.y = sea_cell;
                block(chunks, surface) == Some(BlockId::Water)
                    && block(chunks, surface + IVec3::Y).is_some_and(|b| b != BlockId::Water)
            };
            let rock_radius = 0.16 + sample(0x2a) * 0.31;
            if !sand || density > 0.39 {
                let height = rock_radius * (0.41 + sample(0xda) * 0.45);
                if wet(chunks, at + Vec3::Y * height, scale) {
                    mound(
                        mesh,
                        at - Vec3::Y * 0.04,
                        Vec3::new(rock_radius, height, rock_radius * 0.78),
                        phase,
                        rock,
                    );
                }
                for i in 0..2 {
                    let offset = heading * (0.49 + i as f32 * 0.25)
                        + across * (sample(0x87 + i) - 0.5) * 0.54;
                    let Some((base, _)) = floor(chunks, at + offset, eye_y, scale, steps) else {
                        continue;
                    };
                    let r = 0.09 + sample(0x26 + i) * 0.13;
                    if wet(chunks, base + Vec3::Y * r * 0.6, scale) {
                        mound(
                            mesh,
                            base - Vec3::Y * 0.025,
                            Vec3::new(r, r * 0.61, r * 0.84),
                            phase + i as f32 * 2.4,
                            rock.map(|c| c * (0.86 + 0.22 * sample(0xe1 + i))),
                        );
                    }
                }
            }
            // Grass roots sit in sand beside rocks. Patches can follow a sloping bed.
            if sand && density > 0.47 && at.y > sea - 14.0 {
                for tuft in 0..(1 + (distance < 42.0) as u32) {
                    let offset = -heading * (0.56 + tuft as f32 * 0.35)
                        + across * (sample(0x66 + tuft) - 0.5) * 0.65;
                    let Some((root, substrate)) = floor(chunks, at + offset, eye_y, scale, steps)
                    else {
                        continue;
                    };
                    if matches!(substrate, BlockId::Sand | BlockId::Mud | BlockId::Clay)
                        && wet(chunks, root + Vec3::Y * 0.69, scale)
                    {
                        grass(
                            mesh,
                            root,
                            phase + tuft as f32 * 1.4,
                            time,
                            sample(0x8e + tuft),
                        );
                    }
                }
            }
            if !marine {
                continue;
            }
            let offset = across * (rock_radius + 0.36) - heading * 0.26;
            let Some((rest, substrate)) = floor(chunks, at + offset, eye_y, scale, steps) else {
                continue;
            };
            let species = sample(0x17);
            let size = 0.10 + sample(0x94) * 0.08;
            if !wet(chunks, rest + Vec3::Y * 0.37, scale) {
                continue;
            }
            if species < 0.43 {
                urchin(mesh, rest, size, phase, distance < 49.0);
            } else if species < 0.74 {
                sea_star(mesh, rest, size * 1.5, phase);
            } else if matches!(substrate, BlockId::Sand | BlockId::Gravel | BlockId::Mud) {
                scallop(mesh, rest, size * 1.15, heading, across);
            }
        }
    }
}

fn floor(
    chunks: &ChunkCache,
    anchor: Vec3,
    eye_y: i32,
    scale: f32,
    steps: i32,
) -> Option<(Vec3, BlockId)> {
    let mut cell = (anchor / scale).floor().as_ivec3();
    cell.y = eye_y;
    if block(chunks, cell)? != BlockId::Water {
        return None;
    }
    for _ in 0..steps {
        cell.y -= 1;
        let material = block(chunks, cell)?;
        match material {
            BlockId::Water => {}
            BlockId::Sand
            | BlockId::Gravel
            | BlockId::Stone
            | BlockId::Basalt
            | BlockId::Limestone
            | BlockId::Clay
            | BlockId::Mud
            | BlockId::Dirt => {
                return Some((
                    Vec3::new(anchor.x, (cell.y + 1) as f32 * scale, anchor.z),
                    material,
                ));
            }
            _ => return None,
        }
    }
    None
}

fn mound(mesh: &mut Model, base: Vec3, radii: Vec3, phase: f32, color: [f32; 3]) {
    const SIDES: usize = 7;
    let rim: [Vec3; SIDES] = std::array::from_fn(|i| {
        let angle = phase + i as f32 * TAU / SIDES as f32;
        let variation = (phase + i as f32 * 4.1).sin();
        Vec3::new(angle.cos(), 0.0, angle.sin()) * (0.82 + 0.16 * variation)
    });
    let shoulder = std::array::from_fn::<_, SIDES, _>(|i| {
        base + (rim[i] * 0.75 + Vec3::Y * (0.68 + (phase + i as f32 * 2.3).cos() * 0.16)) * radii
    });
    let peak = base + Vec3::new(0.24 * phase.cos(), 1.0, 0.18 * phase.sin()) * radii;
    for i in 0..SIDES {
        let n = (i + 1) % SIDES;
        let a = base + rim[i] * radii;
        let b = base + rim[n] * radii;
        let outward = rim[i] + rim[n];
        let shade = color.map(|c| c * (0.91 + 0.09 * (phase + i as f32 * 2.3).sin()));
        face(mesh, [a, b, shoulder[n]], outward, shade);
        face(mesh, [a, shoulder[n], shoulder[i]], outward, shade);
        face(mesh, [shoulder[i], shoulder[n], peak], Vec3::Y, color);
    }
}

fn grass(mesh: &mut Model, root: Vec3, phase: f32, time: f32, style: f32) {
    let current = Vec3::new(0.88, 0.0, 0.48) * (0.14 + 0.055 * (time * 1.4 + root.x * 0.55).sin());
    for i in 0..(5 + (style * 4.0) as usize) {
        let angle = phase + i as f32 * 2.39996;
        let out = Vec3::new(angle.cos(), 0.0, angle.sin());
        let width_axis = out.cross(Vec3::Y);
        let height = 0.28 + 0.30 * (angle * 1.7).sin().abs();
        let blade_width = 0.023 + 0.022 * (angle * 3.2).cos().abs();
        let origin = root + out * (0.035 + i as f32 * 0.011);
        let tint = [
            0.24 + 0.19 * style,
            0.40 + height * 0.31,
            0.14 + 0.13 * style,
        ];
        let edge = |u: f32| {
            let center = origin
                + Vec3::Y * (height * u * (1.42 - 0.60 * u))
                + (out * 0.24 + current) * u * u;
            let width = blade_width * (1.0 - u) * (0.65 + 1.6 * u);
            [center - width_axis * width, center + width_axis * width]
        };
        let mut bottom = edge(0.0);
        for segment in 1..=4 {
            let top = edge(segment as f32 * 0.25);
            ribbon(mesh, [bottom[0], bottom[1], top[0]], tint);
            if segment < 4 {
                ribbon(mesh, [bottom[1], top[1], top[0]], tint);
            }
            bottom = top;
        }
    }
}

fn urchin(mesh: &mut Model, at: Vec3, radius: f32, phase: f32, near: bool) {
    let core = [0.15, 0.075, 0.20];
    mound(
        mesh,
        at,
        Vec3::new(radius, radius * 1.37, radius),
        phase,
        core,
    );
    let center = at + Vec3::Y * (radius * 0.49);
    let count = if near { 33 } else { 16 };
    for i in 0..count {
        let angle = phase + i as f32 * 2.39996;
        let y = 0.06 + 0.93 * (i as f32 + 0.5) / count as f32;
        let horizontal = (1.0 - y * y).sqrt();
        let axis = Vec3::new(angle.cos() * horizontal, y, angle.sin() * horizontal);
        let start = center + axis * (radius * 0.72);
        let tip = center + axis * radius * (1.40 + 0.49 * (angle * 4.3).sin().abs());
        let side = axis.cross(Vec3::Y).normalize() * (radius * 0.10);
        let mid = axis.cross(side);
        let ring = [
            start + mid,
            start - mid * 0.5 + side,
            start - mid * 0.5 - side,
        ];
        let spines = [0.24 + y * 0.13, 0.13 + y * 0.07, 0.30 + y * 0.12];
        for side in 0..3 {
            let next = (side + 1) % 3;
            face(
                mesh,
                [ring[side], ring[next], tip],
                (ring[side] + ring[next]) * 0.5 - start,
                spines,
            );
        }
    }
}

fn sea_star(mesh: &mut Model, at: Vec3, radius: f32, phase: f32) {
    let top = [0.88, 0.39, 0.19];
    let edge = [0.64, 0.26, 0.15];
    let center = at + Vec3::Y * (radius * 0.22);
    for i in 0..5 {
        let direction = |a: f32| Vec3::new(a.cos(), 0.0, a.sin());
        let angle = phase + i as f32 * TAU / 5.0;
        let heading = direction(angle);
        let side = heading.cross(Vec3::Y);
        let left = at + (direction(angle + TAU / 10.0) * 0.36 + Vec3::Y * 0.06) * radius;
        let right = at + (direction(angle - TAU / 10.0) * 0.36 + Vec3::Y * 0.06) * radius;
        let elbow = at + (heading * 0.69 + side * 0.08 + Vec3::Y * 0.12) * radius;
        let tip = at
            + (heading * (0.94 + 0.18 * (angle * 4.2).sin()) + side * 0.17 + Vec3::Y * 0.035)
                * radius;
        face(mesh, [center, left, elbow], Vec3::Y, top);
        face(mesh, [center, elbow, right], Vec3::Y, edge);
        face(mesh, [left, tip, elbow], Vec3::Y, edge);
        face(mesh, [right, elbow, tip], Vec3::Y, top);
    }
}

fn scallop(mesh: &mut Model, at: Vec3, size: f32, front: Vec3, side: Vec3) {
    let hinge = at - front * size * 0.36 + Vec3::Y * size * 0.17;
    let arc = |i: u32| {
        let a = -1.26 + i as f32 * (2.52 / 10.0);
        front * a.cos() + side * a.sin()
    };
    let contour = |i: u32| {
        let rib = if i % 2 == 0 { 1.0 } else { 0.89 };
        let dir = arc(i);
        [
            hinge + (dir * 0.57 + Vec3::Y * (0.23 * rib)) * size,
            hinge + (dir * rib - Vec3::Y * 0.10) * size,
        ]
    };
    for i in 0..10 {
        let [a, b] = contour(i);
        let [c, d] = contour(i + 1);
        let tint = if i % 2 == 0 {
            [0.79, 0.66, 0.49]
        } else {
            [0.69, 0.50, 0.33]
        };
        face(mesh, [hinge, a, c], Vec3::Y, tint);
        face(mesh, [a, b, d], Vec3::Y, tint);
        face(mesh, [a, d, c], Vec3::Y, tint);
    }
}

fn face(mesh: &mut Model, vertices: [Vec3; 3], outward: Vec3, tint: [f32; 3]) {
    let normal = (vertices[1] - vertices[0])
        .cross(vertices[2] - vertices[0])
        .normalize_or_zero();
    let normal = if normal.dot(outward) < 0.0 {
        -normal
    } else {
        normal
    };
    mesh.triangle(vertices, normal, tint, 0.0);
}

fn ribbon(mesh: &mut Model, vertices: [Vec3; 3], tint: [f32; 3]) {
    let normal = (vertices[1] - vertices[0])
        .cross(vertices[2] - vertices[0])
        .normalize_or_zero();
    mesh.triangle(vertices, normal, tint, 0.0);
    mesh.triangle(vertices, -normal, tint, 0.0);
}
