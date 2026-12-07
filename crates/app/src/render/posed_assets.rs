//! GPU half of `mesh::models::posed`: the asset pool stays resident and one
//! compute pass writes this frame's posed copies into a vertex buffer that the
//! main pass draws with the scene pipeline.
//!
//! Before this, the scene rebuilt and re-uploaded about 140k anchorage
//! vertices every frame on the main thread (8 MB of transform and copy).
use crate::mesh::{Vertex3, models::posed::Placement};

const VERTEX_BYTES: u64 = std::mem::size_of::<Vertex3>() as u64;

/// `Placement` in `posed_assets.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuPlacement {
    rotation: [f32; 4],
    translation: [f32; 3],
    scale: f32,
    first: u32,
    count: u32,
    out_start: u32,
    ao_strength: f32,
}

pub(super) struct PosedAssets {
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    pool: Option<wgpu::Buffer>,
    pool_capacity: u64,
    pool_uploaded: usize,
    generation: u64,
    placements: Option<wgpu::Buffer>,
    placement_capacity: u64,
    output: Option<wgpu::Buffer>,
    output_capacity: u64,
    bind_group: Option<wgpu::BindGroup>,
    /// Vertices posed this frame; zero skips the dispatch and the draw.
    vertices: u32,
    dispatch: (u32, u32),
    gpu_scratch: Vec<GpuPlacement>,
    uploaded_placements: Vec<u8>,
    dirty: std::sync::atomic::AtomicBool,
}

fn storage_entry(binding: u32, read_only: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

/// Prewarm slot label for the posing compute pipeline.
const PREWARM_LABEL: &str = "posed assets pipeline";

/// The `--lazy-posed-assets-pipeline` launch flag: the posing pipeline is never
/// queued for prewarm (built only on the first non-empty posed dispatch) and is
/// built and reloaded through the shared disk-backed `PipelineCache`, which is
/// written again after that lazy build. Off by default; parsed once.
pub(crate) fn lazy_posed_assets_pipeline() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|arg| arg == "--lazy-posed-assets-pipeline"))
}

/// Cache handle for posing builds: the shared disk cache with the flag on, else none.
fn posed_cache() -> Option<&'static wgpu::PipelineCache> {
    super::pipeline_cache::shared_cache()
}

/// Posing pipeline builds under `--lazy-posed-assets-pipeline`: (builds, of which
/// used the disk cache, last build ms). Profiling only.
static LAZY_BUILDS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static LAZY_CACHED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static LAZY_LAST_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// `(flag on, builds, cached builds, last build ms)` for the pacer readout.
pub(crate) fn lazy_stats() -> (bool, u32, u32, f32) {
    use std::sync::atomic::Ordering;
    (
        lazy_posed_assets_pipeline(),
        LAZY_BUILDS.load(Ordering::Relaxed),
        LAZY_CACHED.load(Ordering::Relaxed),
        LAZY_LAST_US.load(Ordering::Relaxed) as f32 / 1000.0,
    )
}

/// Records one flagged build and, for a cached one, persists the shared cache.
fn note_lazy_build(cached: bool, start: std::time::Instant) {
    use std::sync::atomic::Ordering;
    if !lazy_posed_assets_pipeline() { return; }
    let micros = u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX);
    LAZY_BUILDS.fetch_add(1, Ordering::Relaxed);
    LAZY_LAST_US.store(micros, Ordering::Relaxed);
    let saved = cached && super::pipeline_cache::save_shared_after_first_frame();
    if cached { LAZY_CACHED.fetch_add(1, Ordering::Relaxed); }
    if !crate::render::frame_pacer::first_frame_submitted() { LAZY_BEFORE_FIRST_FRAME.fetch_add(1, Ordering::Relaxed); }
    println!("[startup] posed_assets_lazy cached={cached} ms={:.2} cache_saved={saved}", micros as f64 / 1000.0);
}

/// Flagged posing builds made before the first frame (startup cost; 0 when lazy
/// works), and flagged reloads, of which went through the disk cache.
static LAZY_BEFORE_FIRST_FRAME: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static LAZY_RELOADS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static LAZY_RELOADS_CACHED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// `(builds before first frame, reloads, cached reloads)` for the pacer readout.
pub(crate) fn lazy_reload_stats() -> (u32, u32, u32) {
    use std::sync::atomic::Ordering;
    (
        LAZY_BEFORE_FIRST_FRAME.load(Ordering::Relaxed),
        LAZY_RELOADS.load(Ordering::Relaxed),
        LAZY_RELOADS_CACHED.load(Ordering::Relaxed),
    )
}

/// Records one accepted flagged reload and persists the shared cache it used.
fn note_lazy_reload(cached: bool) {
    use std::sync::atomic::Ordering;
    if !lazy_posed_assets_pipeline() { return; }
    LAZY_RELOADS.fetch_add(1, Ordering::Relaxed);
    if cached {
        LAZY_RELOADS_CACHED.fetch_add(1, Ordering::Relaxed);
        super::pipeline_cache::save_shared_after_first_frame();
    }
}

impl PosedAssets {
    /// With `--prewarm-pipelines`, queues this build for the background worker
    /// after the first frame; off, nothing is queued and the first posed entity
    /// builds it as before. `--lazy-posed-assets-pipeline` never queues it.
    pub(super) fn queue_prewarm(device: &wgpu::Device) {
        if lazy_posed_assets_pipeline() || !super::pipeline_cache::prewarm_pipelines() || !Self::supported(&device.limits()) {
            return;
        }
        let owned = device.clone();
        super::pipeline_cache::eager_tier(
            &std::sync::OnceLock::new(),
            PREWARM_LABEL,
            super::pipeline_cache::TIER_DEFERRED,
            move || Self::new(&owned),
        );
    }

    /// First use: takes the background build when prewarm is on, else builds now.
    pub(super) fn first_use(device: &wgpu::Device) -> Self {
        if super::pipeline_cache::prewarm_pipelines() {
            super::pipeline_cache::timed(PREWARM_LABEL, true, || Self::new(device))
        } else {
            Self::new(device)
        }
    }

    pub(super) fn new(device: &wgpu::Device) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("posed assets layout"),
            entries: &[
                storage_entry(0, true),
                storage_entry(1, true),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(16),
                    },
                    count: None,
                },
                storage_entry(3, false),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("posed assets pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("posed assets shader"),
            source: wgpu::ShaderSource::Wgsl(crate::shader_sources::posed_assets_shader_source().into()),
        });
        let cache = posed_cache();
        let start = std::time::Instant::now();
        let pipeline = crate::render::frame_pacer::time_pipeline("posed assets pipeline", || device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("posed assets pipeline"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("cs_pose"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache,
        }));
        note_lazy_build(cache.is_some(), start);
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("posed assets params"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            layout,
            params,
            pool: None,
            pool_capacity: 0,
            pool_uploaded: 0,
            generation: u64::MAX,
            placements: None,
            placement_capacity: 0,
            output: None,
            output_capacity: 0,
            bind_group: None,
            vertices: 0,
            dispatch: (0, 0),
            gpu_scratch: Vec::new(),
            uploaded_placements: Vec::new(),
            dirty: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Development reload: rebuilds the posing pipeline from `source` with the same
    /// layout and entry point; on a validation error the old pipeline stays.
    pub(super) fn reload(&mut self, device: &wgpu::Device, source: String) -> Result<(), String> {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("posed assets pipeline layout (reloaded)"),
            bind_group_layouts: &[Some(&self.layout)],
            immediate_size: 0,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("posed assets shader (reloaded)"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let cache = posed_cache();
        let pipeline = crate::render::frame_pacer::time_pipeline("posed assets pipeline (reloaded)", || device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("posed assets pipeline (reloaded)"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("cs_pose"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache,
        }));
        match pollster::block_on(scope.pop()) {
            Some(error) => Err(error.to_string()),
            None => {
                note_lazy_reload(cache.is_some());
                self.pipeline = pipeline;
                self.dirty.store(true, std::sync::atomic::Ordering::Relaxed);
                Ok(())
            }
        }
    }

    pub(super) fn supported(limits: &wgpu::Limits) -> bool {
        limits.max_storage_buffers_per_shader_stage >= 3
            && limits.max_uniform_buffers_per_shader_stage >= 1
            && limits.max_bindings_per_bind_group >= 4
            && limits.max_compute_invocations_per_workgroup >= 64
            && limits.max_compute_workgroup_size_x >= 64
            && limits.max_compute_workgroups_per_dimension > 0
    }

    /// Bring the resident pool up to date and write this frame's placements.
    pub(super) fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        placements: &[Placement],
        pool: &[Vertex3],
        generation: u64,
    ) {
        self.vertices = 0;
        let limits = device.limits();
        let total: u64 = placements.iter().map(|p| u64::from(p.count)).sum();
        if total == 0 || total > u64::from(u32::MAX)
            || placements.len() > limits.max_compute_workgroups_per_dimension as usize
        {
            self.uploaded_placements.clear();
            self.dirty.store(false, std::sync::atomic::Ordering::Relaxed);
            return;
        }
        let limit = u64::from(limits.max_storage_buffer_binding_size).min(limits.max_buffer_size);
        let pool_bytes = pool.len() as u64 * VERTEX_BYTES;
        let placement_bytes = std::mem::size_of_val(placements) as u64;
        let gpu_placement_bytes = placements.len() as u64 * std::mem::size_of::<GpuPlacement>() as u64;
        if pool_bytes.next_power_of_two().max(1 << 20) > limit
            || (total * VERTEX_BYTES).next_power_of_two().max(1 << 20) > limit
            || gpu_placement_bytes.next_power_of_two().max(4096) > limit
        {
            self.uploaded_placements.clear();
            self.dirty.store(false, std::sync::atomic::Ordering::Relaxed);
            return;
        }
        let mut rebind = false;
        let mut pool_changed = false;
        if generation != self.generation || pool_bytes > self.pool_capacity {
            self.pool_capacity = pool_bytes.next_power_of_two().max(1 << 20);
            self.pool = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("posed assets pool"),
                size: self.pool_capacity,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.pool_uploaded = 0;
            self.generation = generation;
            rebind = true;
        }
        if let Some(buffer) = &self.pool
            && self.pool_uploaded < pool.len() {
                let offset = self.pool_uploaded as u64 * VERTEX_BYTES;
                queue.write_buffer(buffer, offset, bytemuck::cast_slice(&pool[self.pool_uploaded..]));
                self.pool_uploaded = pool.len();
                pool_changed = true;
            }
        let placement_bytes = (placements.len() * std::mem::size_of::<GpuPlacement>()) as u64;
        if placement_bytes > self.placement_capacity {
            self.placement_capacity = placement_bytes.next_power_of_two().max(4096);
            self.placements = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("posed assets placements"),
                size: self.placement_capacity,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            rebind = true;
        }
        let output_bytes = total * VERTEX_BYTES;
        if output_bytes > self.output_capacity {
            self.output_capacity = output_bytes.next_power_of_two().max(1 << 20);
            self.output = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("posed assets vertices"),
                size: self.output_capacity,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }));
            rebind = true;
        }
        let (Some(pool_buffer), Some(placement_buffer), Some(output)) = (&self.pool, &self.placements, &self.output)
        else {
            return;
        };
        let mut out_start = 0u32;
        self.gpu_scratch.clear();
        self.gpu_scratch.extend(placements.iter().map(|p| {
            let gpu = GpuPlacement {
                rotation: p.rotation.to_array(),
                translation: p.translation.to_array(),
                scale: p.scale,
                first: p.first,
                count: p.count,
                out_start,
                ao_strength: p.ao_strength,
            };
            out_start += p.count;
            gpu
        }));
        let bytes: &[u8] = bytemuck::cast_slice(&self.gpu_scratch);
        let placements_changed = if rebind {
            true
        } else {
            bytes != self.uploaded_placements.as_slice()
        };
        if placements_changed {
            queue.write_buffer(placement_buffer, 0, bytes);
            queue.write_buffer(&self.params, 0, bytemuck::cast_slice(&[placements.len() as u32, total as u32, 0, 0]));
            self.uploaded_placements.clear();
            self.uploaded_placements.extend_from_slice(bytes);
        }
        if rebind || pool_changed || placements_changed {
            self.dirty.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        if rebind || self.bind_group.is_none() {
            self.bind_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("posed assets bind group"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: pool_buffer.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: placement_buffer.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 2, resource: self.params.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 3, resource: output.as_entire_binding() },
                ],
            }));
        }
        self.vertices = total as u32;
        let largest = placements.iter().map(|p| p.count).max().unwrap_or(0);
        let groups = largest.div_ceil(64).min(16).min(limits.max_compute_workgroups_per_dimension);
        self.dispatch = (groups, placements.len() as u32);
    }

    /// Record before the pass that draws them.
    pub(super) fn record(&self, encoder: &mut wgpu::CommandEncoder) {
        let Some(bind_group) = self.bind_group.as_ref().filter(|_| self.vertices > 0) else {
            return;
        };
        if !self.dirty.swap(false, std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("posed assets pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, bind_group, &[]);
        pass.dispatch_workgroups(self.dispatch.0, self.dispatch.1, 1);
    }

    /// The posed vertices, if any, for a scene-pipeline draw.
    pub(super) fn vertices(&self) -> Option<(wgpu::BufferSlice<'_>, u32)> {
        let output = self.output.as_ref().filter(|_| self.vertices > 0)?;
        Some((output.slice(..u64::from(self.vertices) * VERTEX_BYTES), self.vertices))
    }
}

#[cfg(test)]
#[path = "posed_assets_tests.rs"]
mod tests;
