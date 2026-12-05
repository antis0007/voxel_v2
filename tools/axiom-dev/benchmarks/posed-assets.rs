use std::{cell::Cell, time::{Duration, Instant}};
use glam::{Quat, Vec3};

mod before;
mod after;

mod shader_sources {
    thread_local! { pub(super) static BASELINE: super::Cell<bool> = const { super::Cell::new(true) }; }
    pub fn posed_assets_shader_source() -> String {
        BASELINE.with(|baseline| if baseline.get() {
            include_str!("before.wgsl").into()
        } else {
            include_str!("after.wgsl").into()
        })
    }
}

mod mesh {
    #[repr(C)]
    #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
    pub struct Vertex3 {
        pub pos: [f32; 3],
        pub color: [f32; 3],
        pub normal: [f32; 3],
        pub surface: [f32; 4],
        pub ao_strength: f32,
    }

    pub mod models {
        pub mod posed {
            #[derive(Clone, Copy)]
            pub struct Placement {
                pub first: u32,
                pub count: u32,
                pub rotation: glam::Quat,
                pub translation: glam::Vec3,
                pub scale: f32,
            }
        }
    }
}

use mesh::{Vertex3, models::posed::Placement};

fn compare_gpu(device: &wgpu::Device, queue: &wgpu::Queue, placements: &[Placement], pool: &[Vertex3]) {
    let mut before = before::PosedAssets::new(device);
    shader_sources::BASELINE.with(|baseline| baseline.set(false));
    let mut after = after::PosedAssets::new(device);
    before.upload(device, queue, placements, pool, 1);
    after.upload(device, queue, placements, pool, 1);
    let vertices = placements.iter().map(|placement| placement.count).sum::<u32>();
    assert_eq!(before.vertices().unwrap().1, vertices);
    assert_eq!(after.vertices().unwrap().1, vertices);
    let bytes = u64::from(vertices) * size_of::<Vertex3>() as u64;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("paired pose readback"),
        size: 2 * bytes,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    before.record(&mut encoder);
    after.record(&mut encoder);
    encoder.copy_buffer_to_buffer(before.vertices().unwrap().0.buffer(), 0, &readback, 0, bytes);
    encoder.copy_buffer_to_buffer(after.vertices().unwrap().0.buffer(), 0, &readback, bytes, bytes);
    let index = queue.submit([encoder.finish()]);
    readback.slice(..).map_async(wgpu::MapMode::Read, |result| result.unwrap());
    device.poll(wgpu::PollType::Wait { submission_index: Some(index), timeout: Some(Duration::from_secs(30)) }).unwrap();
    {
        let mapped = readback.slice(..).get_mapped_range().unwrap();
        let (a, b) = mapped.split_at(bytes as usize);
        assert!(a.iter().any(|byte| *byte != 0));
        assert!(a == b, "paired dispatches generated different vertex bytes");
    }
    readback.unmap();
    let dispatch = |record: &dyn Fn(&mut wgpu::CommandEncoder)| {
        let start = Instant::now();
        let mut encoder = device.create_command_encoder(&Default::default());
        for _ in 0..8 { record(&mut encoder); }
        let index = queue.submit([encoder.finish()]);
        device.poll(wgpu::PollType::Wait { submission_index: Some(index), timeout: Some(Duration::from_secs(30)) }).unwrap();
        start.elapsed().as_nanos()
    };
    let run_before = || dispatch(&|encoder| before.record(encoder));
    let run_after = || dispatch(&|encoder| after.record(encoder));
    for sample in 0..20 {
        let (a, b) = if sample % 2 == 0 { (run_before(), run_after()) } else {
            let b = run_after();
            (run_before(), b)
        };
        if sample >= 4 { println!("pose {a} {b}"); }
    }
}

fn main() {
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    eprintln!("{:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let pool: Vec<_> = (0..2048).map(|i| Vertex3 {
        pos: [i as f32 * 0.03125, 5.0, -11.0],
        color: [0.5, 0.4, 0.3],
        normal: [0.0, 1.0, 0.0],
        surface: [1.0, 0.0, 62.0, 0.25],
        ao_strength: 1.0,
    }).collect();
    let placements: Vec<_> = (0..128).map(|i| Placement {
        first: i % 2 * 96, count: 640 + i % 16 * 64,
        rotation: Quat::from_rotation_y(i as f32 / 32.0),
        translation: Vec3::new(i as f32 * 2.0, 12_000.0, 30.0),
        scale: 0.25,
    }).collect();
    compare_gpu(&device, &queue, &placements, &pool);
}
