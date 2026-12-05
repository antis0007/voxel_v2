use glam::{IVec2, Vec3};

use crate::fluid::ripples::RippleField;

// Keep in sync with WaterRippleTile in world_shader.wgsl.
const SIDE: usize = 64;
const HEADER_BYTES: u64 = 16;

pub(super) struct Tile {
    pub buffer: wgpu::Buffer,
    samples: Vec<[f32; 2]>,
    uploaded: Vec<[f32; 2]>,
    header: [i32; 4],
    active: bool,
    prepared: Option<(u64, IVec2)>,
}

impl Tile {
    pub fn new(device: &wgpu::Device) -> Self {
        let samples = vec![[0.0; 2]; SIDE * SIDE];
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("surface water ripples"),
            size: HEADER_BYTES + std::mem::size_of_val(samples.as_slice()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let uploaded = samples.clone();
        Self { buffer, samples, uploaded, header: [0; 4], active: false, prepared: None }
    }

    pub fn upload(&mut self, queue: &wgpu::Queue, field: Option<&RippleField>, eye_voxels: Vec3) {
        let eye = eye_voxels.floor().as_ivec3();
        let origin = IVec2::new(eye.x, eye.z) - IVec2::splat(SIDE as i32 / 2);
        let revision = field.map_or(0, RippleField::render_revision);
        let prepared = (revision, origin);
        // Sub-voxel camera movement and frames between solver steps need no
        // tile clear, sparse-field scan, comparison, or GPU writes. Revisions
        // are unique across fields, including replacement worlds.
        if self.prepared == Some(prepared) {
            return;
        }
        let active = field.is_some_and(|field| {
            !field.is_empty() && field.fill_render_tile(origin, SIDE, &mut self.samples)
        });
        if active {
            // A small splash changes only a portion of the tile. Upload one
            // contiguous changed span, including cleared trailing wave cells,
            // rather than the entire 32 KiB tile or many tiny queue writes.
            let first_pos = self.samples.iter().zip(&self.uploaded).position(|(a, b)| a != b);
            let last_pos = self.samples.iter().zip(&self.uploaded).rposition(|(a, b)| a != b);
            if let (Some(first), Some(last)) = (first_pos, last_pos) {
                let stride = std::mem::size_of::<[f32; 2]>() as u64;
                if let Some(span) = self.samples.get(first..=last) {
                    queue.write_buffer(&self.buffer, HEADER_BYTES + first as u64 * stride,
                        bytemuck::cast_slice(span));
                    std::mem::swap(&mut self.uploaded, &mut self.samples);
                }
            }
        }
        if active || self.active {
            let header = [origin.x, origin.y, i32::from(active), 0];
            if header != self.header {
                queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(&header));
                self.header = header;
            }
        }
        self.active = active;
        self.prepared = Some(prepared);
    }
}
