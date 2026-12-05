use super::Model;
use crate::egui_ui::held_art::{self, Art};
use crate::render::{TorchLight, torch_light_budget};
use crate::world::factory::{Node, bin};
use crate::world::{BlockId, World, inventory::Item};
use glam::{Quat, Vec3};

/// The cabinet and inset display are authored in front-facing metre coordinates.
pub(super) fn draw(mesh: &mut Model, origin: Vec3, node: &Node, viewer: Vec3) {
    let front = node.facing.as_vec3();
    let rotation = Quat::from_rotation_y(front.x.atan2(front.z));
    let center = origin + Vec3::splat(0.5);
    let place = |p: Vec3| center + rotation * (p - Vec3::splat(0.5));
    let mut panel = |lo: [f32; 3], hi: [f32; 3], color, glow| {
        let (lo, hi) = (Vec3::from_array(lo), Vec3::from_array(hi));
        mesh.cuboid(place((lo + hi) * 0.5), hi - lo, rotation, color, glow);
    };

    let steel = [0.31, 0.32, 0.33];
    let charcoal = [0.14, 0.15, 0.15];
    panel([0.009, 0.009, 0.009], [0.991, 0.991, 0.842], charcoal, 0.0);
    panel(
        [0.010, 0.010, 0.842],
        [0.990, 0.990, 0.884],
        [0.065, 0.068, 0.068],
        0.0,
    );
    panel([0.012, 0.875, 0.883], [0.988, 0.989, 0.993], steel, 0.0);
    panel([0.012, 0.011, 0.883], [0.988, 0.101, 0.993], charcoal, 0.0);
    panel([0.165, 0.275, 0.882], [0.835, 0.326, 0.968], charcoal, 0.0);
    panel(
        [0.175, 0.089, 0.883],
        [0.825, 0.270, 0.912],
        [0.03, 0.031, 0.032],
        0.0,
    );

    let on = bin::ejecting(node);
    let color = bin::color(node.upgrade);
    for (lo, hi) in [(0.012, 0.177), (0.823, 0.988)] {
        panel([lo, 0.101, 0.883], [hi, 0.875, 0.991], charcoal, 0.0);
        panel(
            [lo + 0.038, 0.405, 0.990],
            [hi - 0.028, 0.844, 0.998],
            steel,
            0.0,
        );
        panel(
            [lo + 0.038, 0.298, 0.990],
            [hi - 0.028, 0.369, 0.998],
            [0.24, 0.25, 0.25],
            0.0,
        );
        panel(
            [lo + 0.037, 0.100, 0.991],
            [hi - 0.064, 0.225, 0.997],
            if on { color } else { color.map(|c| c * 0.32) },
            if on { 1.7 } else { 0.0 },
        );
    }

    let to_camera = viewer - center;
    if to_camera.length_squared() > 14.0 * 14.0 || to_camera.dot(front) <= 0.5 {
        return;
    }
    let Some(stock) = node.bin_stock else { return };
    let mut tile = |corners: [Vec3; 4], color, glow| {
        let [a, b, c, d] = corners.map(place);
        mesh.triangle([a, b, c], front, color, glow);
        mesh.triangle([a, c, d], front, color, glow);
    };
    let rect = |x: f32, y: f32, z: f32, w: f32, h: f32| {
        [
            Vec3::new(x, y, z),
            Vec3::new(x + w, y, z),
            Vec3::new(x + w, y + h, z),
            Vec3::new(x, y + h, z),
        ]
    };
    match stock.item {
        Item::Block(BlockId::SearedBrick) => cube(BlockId::SearedBrick, &mut tile),
        item => match held_art::art(item) {
            Art::Block(block) => cube(block, &mut tile),
            Art::Icon(icon) => {
                let (width, height, pixels) = held_art::icon_texels(icon);
                let px = 0.38 / width.max(height).max(1) as f32;
                for (i, texel) in pixels.into_iter().enumerate() {
                    let Some((_, rgb)) = texel else { continue };
                    let x = 0.5 + (i as f32 % width as f32 - width as f32 * 0.5) * px;
                    let y = 0.59 + (height as f32 * 0.5 - (i / width) as f32 - 1.0) * px;
                    tile(
                        rect(x, y, 0.916, px, px),
                        rgb.map(|c| c as f32 / 255.0),
                        0.0,
                    );
                }
            }
            Art::Wand(_) => {}
        },
    }

    const DIGITS: [u16; 10] = [
        0b111_101_101_101_111,
        0b010_110_010_010_111,
        0b111_001_111_100_111,
        0b111_001_111_001_111,
        0b101_101_111_001_001,
        0b111_100_111_001_111,
        0b111_100_111_101_111,
        0b111_001_010_010_010,
        0b111_101_111_101_111,
        0b111_101_111_001_111,
    ];
    const PIXEL: f32 = 0.024;
    let count = stock.count.to_string();
    let left = 0.5 - (count.len() as f32 * 4.0 - 1.0) * PIXEL * 0.5;
    for (i, digit) in count.bytes().enumerate() {
        let glyph = DIGITS[(digit - b'0') as usize];
        for row in 0..5 {
            for col in 0..3 {
                if glyph & (1 << (14 - row * 3 - col)) != 0 {
                    let x = left + (i * 4 + col) as f32 * PIXEL;
                    let y = 0.116 + (4 - row) as f32 * PIXEL;
                    tile(rect(x, y, 0.918, PIXEL, PIXEL), [0.93, 0.95, 0.91], 0.65);
                }
            }
        }
    }
}

/// A miniature orthographic cube just behind the front frame.
fn cube(block: BlockId, tile: &mut impl FnMut([Vec3; 4], [f32; 3], f32)) {
    let turn = Quat::from_rotation_x(0.48) * Quat::from_rotation_y(-0.63);
    let extent = 0.28;
    let grid = if block == BlockId::SearedBrick {
        12
    } else {
        held_art::FACE
    };
    let texel = extent / grid as f32;
    for (normal, right, down, shade) in [
        (Vec3::Z, Vec3::X, Vec3::NEG_Y, 0.78),
        (Vec3::X, Vec3::NEG_Z, Vec3::NEG_Y, 0.59),
        (Vec3::Y, Vec3::X, Vec3::Z, 1.0),
    ] {
        let corner = (normal - right - down) * (extent * 0.5);
        for y in 0..grid {
            for x in 0..grid {
                let a = corner + (right * x as f32 + down * y as f32) * texel;
                let b = a + right * texel;
                let d = a + down * texel;
                let corners = [a, b, b + down * texel, d]
                    .map(|p| Vec3::new(0.5, 0.593, 0.934) + (turn * p) * Vec3::new(1.0, 1.0, 0.22));
                let color = if block == BlockId::SearedBrick {
                    let offset = if (y / 3 + u32::from(normal == Vec3::X)) % 2 == 0 {
                        0
                    } else {
                        3
                    };
                    let tone = if y % 3 == 2 || (x + offset) % 6 == 0 {
                        0.17
                    } else {
                        0.33 + ((x * 7 + y * 13) % 7) as f32 * 0.009
                    };
                    [tone, tone * 1.014, tone * 1.06]
                } else {
                    held_art::block_texel(block, normal == Vec3::Y, x, y)
                };
                tile(corners, color.map(|c| c * shade), 0.0);
            }
        }
    }
}

pub(crate) fn append_lights(world: &World, viewer: Vec3, lights: &mut Vec<TorchLight>) {
    let scale = world.voxel_scale.meters();
    let mut nearest: Vec<_> = world
        .factory
        .nodes
        .iter()
        .filter_map(|(&p, n)| {
            if !bin::ejecting(n) {
                return None;
            }
            let position =
                p.as_vec3() * scale + Vec3::new(0.5, 0.22, 0.5) + n.facing.as_vec3() * 0.54;
            let distance = position.distance_squared(viewer);
            (distance <= 32.0 * 32.0).then_some((distance, p, position, n.upgrade))
        })
        .collect();
    nearest.sort_unstable_by(|a, b| {
        a.0.total_cmp(&b.0)
            .then_with(|| a.1.to_array().cmp(&b.1.to_array()))
    });
    let budget = torch_light_budget();
    for (_, _, position, tier) in nearest.into_iter().take(4) {
        if lights.len() >= budget {
            lights.pop();
        }
        lights.insert(
            0,
            TorchLight {
                position,
                radius: 4.2,
                color: bin::color(tier),
                strength: 1.8,
                temperature_c: crate::fire_style::fallback_temperature(),
                moving: false,
                flame: false,
            },
        );
    }
}
