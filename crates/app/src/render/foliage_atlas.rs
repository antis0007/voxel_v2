//! Bake the artist's pixel masks, pigment and relief into one mipmapped array.
use crate::foliage::{PROFILES, Profile};
use glam::Vec3;
use wgpu::util::DeviceExt;

const SIZE: usize = 64;

pub(super) struct Atlas {
    pub view: wgpu::TextureView,
    pub sampler: wgpu::Sampler,
}

fn byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn bake(profile: &Profile) -> [Vec<u8>; 2] {
    let art = image::load_from_memory_with_format(profile.art, image::ImageFormat::Png)
        .unwrap_or_else(|error| panic!("invalid foliage art for {:?}: {error}", profile.block))
        .into_rgba8();
    assert_eq!(art.dimensions(), (SIZE as u32, SIZE as u32), "foliage tiles must match the atlas");
    let texel = |x: i32, y: i32| {
        let wrap = |v: i32| v.rem_euclid(SIZE as i32) as u32;
        *art.get_pixel(wrap(x), wrap(y))
    };
    let brightness = |pixel: image::Rgba<u8>| {
        Vec3::new(pixel[0] as f32, pixel[1] as f32, pixel[2] as f32)
            .dot(Vec3::new(0.21, 0.72, 0.07)) / 255.0
    };
    let height = |x: i32, y: i32| {
        let pixel = texel(x, y);
        (0.43 + 0.43 * brightness(pixel)) * (f32::from(pixel[3]) / 255.0) + 0.10
    };
    let mut pigment = Vec::with_capacity(SIZE * SIZE * 4);
    let mut normals = Vec::with_capacity(SIZE * SIZE * 4);
    for y in 0..SIZE as i32 {
        for x in 0..SIZE as i32 {
            let pixel = texel(x, y);
            // Bleed colour into transparent edge pixels so small mips keep
            // the painted edge colours. The coverage channel is untouched.
            let rgb = if pixel[3] != 0 {
                Vec3::new(pixel[0] as f32, pixel[1] as f32, pixel[2] as f32) / 255.0
            } else {
                let mut sum = Vec3::ZERO;
                let mut count = 0.0f32;
                for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                    let neighbor = texel(x + dx, y + dy);
                    if neighbor[3] != 0 {
                        sum += Vec3::new(neighbor[0] as f32, neighbor[1] as f32, neighbor[2] as f32);
                        count += 1.0;
                    }
                }
                sum / (255.0 * count.max(1.0))
            };
            // These channels modulate the existing species and biome tint.
            let color = Vec3::splat(0.29) + rgb * 0.73;
            // Pigment alpha carries a third layer of painted blades at a
            // different phase for dense crowns. No additional texture fetch.
            let backing = texel(x + 17, y - 23);
            let backing_coverage = f32::from(backing[3]) / 255.0;
            let backing_mask = backing_coverage * (0.65 + 0.35 * brightness(backing));
            pigment.extend([byte(color.x), byte(color.y), byte(color.z), byte(backing_mask)]);

            let (normal, thinness) = if pixel[3] == 0 {
                (Vec3::Z, 0.48)
            } else {
                let dx = height(x - 1, y) - height(x + 1, y);
                let dy = height(x, y - 1) - height(x, y + 1);
                let normal = Vec3::new(dx, dy, 1.25).normalize();
                (normal, (0.34 + 0.26 * brightness(pixel) + 0.19 * dx.hypot(dy)).min(0.85))
            };
            normals.extend([byte(normal.x * 0.5 + 0.5), byte(normal.y * 0.5 + 0.5), byte(thinness), pixel[3]]);
        }
    }
    [pigment, normals]
}

// Linear data throughout (including pigment multipliers). Coverage is kept
// as the true area average. The shader closes unresolved pores instead of
// thresholding small mips, preserving the authored crown's distant density.
fn append_mips(mut pixels: Vec<u8>, data: &mut Vec<u8>) {
    let mut size = SIZE;
    loop {
        data.extend_from_slice(&pixels);
        if size == 1 { break; }
        let next_size = size / 2;
        let mut next = vec![0; next_size * next_size * 4];
        for y in 0..next_size {
            for x in 0..next_size {
                for c in 0..4 {
                    let mut sum = 0u16;
                    for dy in 0..2 { for dx in 0..2 {
                        sum += pixels[((y * 2 + dy) * size + x * 2 + dx) * 4 + c] as u16;
                    } }
                    next[(y * next_size + x) * 4 + c] = ((sum + 2) / 4) as u8;
                }
            }
        }
        pixels = next;
        size = next_size;
    }
}

impl Atlas {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let mut data = Vec::new();
        for profile in &PROFILES {
            for layer in bake(profile) { append_mips(layer, &mut data); }
        }
        let texture = device.create_texture_with_data(queue, &wgpu::TextureDescriptor {
            label: Some("foliage pigment, normals and coverage"),
            size: wgpu::Extent3d { width: SIZE as u32, height: SIZE as u32, depth_or_array_layers: (PROFILES.len() * 2) as u32 },
            mip_level_count: SIZE.ilog2() + 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        }, wgpu::util::TextureDataOrder::LayerMajor, &data);
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default()
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("foliage pixel and mip sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        Self { view, sampler }
    }
}
