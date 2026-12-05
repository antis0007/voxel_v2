//! The shader traversal of `shaders/ray_tree.wgsl` against the CPU reference
//! `engine_voxel::ray_tree::RayTree::raycast`, one ray per pixel.
use crate::shader_sources::{RAY_TREE_PROBE_SIZE as SIZE, ray_tree_probe_shader_source};
use engine_voxel::ray_tree::{self, RayTree};
use glam::{IVec3, Vec3};
use wgpu::util::DeviceExt;

const ROW_BYTES: u32 = SIZE * 16;

fn hash(a: u32, b: u32) -> f32 {
    let mut h = a.wrapping_mul(0x9e37_79b1) ^ b.wrapping_mul(0x85eb_ca77) ^ 0x5bd1_e995;
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    (h ^ h >> 13) as f32 / u32::MAX as f32
}

/// Stepped ground, floating voxels and a solid base: full, mixed and empty bricks.
fn solid(p: IVec3) -> bool {
    let ground = 9 + (hash((p.x / 5) as u32, (p.z / 5) as u32) * 9.0) as i32;
    p.y < ground || p.y < 4 || (p.y > 24 && hash(p.x as u32 * 33 + p.y as u32, p.z as u32) < 0.04)
}

/// One `[origin.xyz, 0, dir.xyz, max_t]` per pixel: starts inside and outside the chunk.
fn rays() -> Vec<[f32; 8]> {
    (0..SIZE * SIZE)
        .map(|n| {
            let r = |k: u32| hash(n, k);
            let origin = Vec3::new(r(0), r(1), r(2)) * 48.0 - Vec3::splat(8.0);
            let dir = (Vec3::new(r(3), r(4), r(5)) - Vec3::splat(0.5)).normalize_or(Vec3::Y);
            [origin.x, origin.y, origin.z, 0.0, dir.x, dir.y, dir.z, 200.0]
        })
        .collect()
}

fn gpu_hits(device: &wgpu::Device, queue: &wgpu::Queue, tree: &RayTree, rays: &[[f32; 8]]) -> Vec<[f32; 4]> {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ray tree probe"),
        source: wgpu::ShaderSource::Wgsl(ray_tree_probe_shader_source().into()),
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("ray tree probe"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_ray_tree_probe"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_ray_tree_probe"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::TextureFormat::Rgba32Float.into())],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    let storage = |label, contents: &[u8]| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents, usage: wgpu::BufferUsages::STORAGE })
    };
    let words = storage("ray tree words", bytemuck::cast_slice(&tree.gpu_words()));
    let ray_buffer = storage("ray tree probe rays", bytemuck::cast_slice(rays));
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ray tree probe"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: words.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: ray_buffer.as_entire_binding() },
        ],
    });
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ray tree probe"),
        size: wgpu::Extent3d { width: SIZE, height: SIZE, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ray tree probe readback"),
        size: u64::from(ROW_BYTES * SIZE),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            multiview_mask: None,
            label: Some("ray tree probe"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(ROW_BYTES), rows_per_image: Some(SIZE) },
        },
        wgpu::Extent3d { width: SIZE, height: SIZE, depth_or_array_layers: 1 },
    );
    let submission = queue.submit([encoder.finish()]);
    let (sender, receiver) = std::sync::mpsc::channel();
    readback.slice(..).map_async(wgpu::MapMode::Read, move |r| {
        let _ = sender.send(r);
    });
    device
        .poll(wgpu::PollType::Wait { submission_index: Some(submission), timeout: Some(std::time::Duration::from_secs(10)) })
        .unwrap();
    receiver.recv_timeout(std::time::Duration::from_secs(1)).unwrap().unwrap();
    let pixels = bytemuck::cast_slice::<u8, [f32; 4]>(&readback.slice(..).get_mapped_range().expect("GPU readback range")).to_vec();
    readback.unmap();
    pixels
}

#[test]
#[ignore = "native GPU readback; run with just test-gpu"]
fn gpu_ray_tree_traversal_matches_the_cpu_reference() {
    let adapter = engine_gpu::test_adapter();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let tree = RayTree::build(solid);
    let rays = rays();
    let gpu = gpu_hits(&device, &queue, &tree, &rays);
    let (mut hits, mut disagree, mut worst) = (0usize, 0usize, 0.0f32);
    for (ray, pixel) in rays.iter().zip(&gpu) {
        let cpu = tree.raycast(Vec3::new(ray[0], ray[1], ray[2]), Vec3::new(ray[4], ray[5], ray[6]), ray[7]);
        match (cpu, pixel[0] >= 0.0) {
            (Some(hit), true) => {
                hits += 1;
                worst = worst.max((hit.t - pixel[0]).abs());
                let cell = IVec3::new(pixel[1] as i32, pixel[2] as i32, pixel[3] as i32);
                // A ray through a shared edge may report either voxel; both must be solid.
                assert!(cell.cmpge(IVec3::ZERO).all() && cell.cmplt(IVec3::splat(ray_tree::SIZE)).all() && solid(cell),
                    "GPU hit an empty voxel {cell}");
                disagree += usize::from(cell != hit.cell);
            }
            (None, false) => {}
            _ => disagree += 1,
        }
    }
    println!("[ray-tree-probe] rays {} hits {hits} disagreements {disagree} worst distance error {worst} on {:?}",
        rays.len(), adapter.get_info().backend);
    assert!(hits > rays.len() / 4, "the fixture must exercise real hits: {hits}");
    assert!(worst < 1e-3, "GPU and CPU hit distances differ by {worst} voxels");
    // Float rounding may flip a grazing ray; anything more is a traversal bug.
    assert!(disagree <= rays.len() / 1000, "{disagree} rays disagree between GPU and CPU");
}
