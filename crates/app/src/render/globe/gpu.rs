//! Globe tile pipeline: uniforms, per-tile instances and the draw.

use super::bake::TileData;
use super::chart;
use super::gpu_tiles::{MAX_RESIDENT, TilePool, grid_indices, instance};
use super::scheduler::Selection;
use super::shell::Light;
use super::shell_gpu::{self, SHELL_FACES, ShellResources};
use super::shell_worker::ShellBake;
use super::band::GlobeMask;
use super::tile::{TILE_CELLS, TILE_SAMPLES, TileId};
use glam::{DVec2, DVec3, Mat3, Mat4, Vec3};
use std::{collections::HashMap, time::Instant};

const MORPH_SECONDS: f32 = 0.35;

/// Tile vertex grid edge: the 65x65 lattice plus a skirt ring (`GLOBE_SKIRT_SIDE`).
pub const SKIRT_SIDE: u32 = TILE_SAMPLES + 2;
pub const TILE_INDEX_COUNT: u32 = (SKIRT_SIDE - 1) * (SKIRT_SIDE - 1) * 6;
const LOW_POWER_SIDE: u32 = TILE_CELLS / 2 + 3;
const LOW_POWER_INDEX_COUNT: u32 = (LOW_POWER_SIDE - 1) * (LOW_POWER_SIDE - 1) * 6;
pub(in crate::render) const LOW_POWER_GRID: u32 = 1 << 7;
/// The shell has no skirt; it draws the bare lattice.
pub const SHELL_INDEX_COUNT: u32 = TILE_CELLS * TILE_CELLS * 6;

crate::shader_sources::host_struct! {
    #[derive(Debug)]
    pub struct GlobeUniform {
        /// Absolute eye in body space; only lighting and the air path read it. `w` is the night-light count.
        pub eye_body: [f32; 4],
        pub sun_dir_body: [f32; 4],
        pub radius_m: f32,
        pub sea_level_m: f32,
        pub focal_px: f32,
        /// Bit 0 lean tier, bit 1 cloud shadow on, bit 2 night lights on, bits 8-15 debug view id.
        pub flags: u32,
        /// Moon direction in body space, w moon strength (1 = a risen planet moon).
        pub moon_body: [f32; 4],
        /// Sun transmittance at the camera from the sky probe, the term the planet cover is lit with.
        /// The renderer copies it over this slot on the GPU each frame (`Globe::local_light_slots`).
        pub local_sun: [f32; 4],
        /// Sky radiance from the same probe, copied the same way: zenith, solar horizon,
        /// antisolar horizon, low solar sky.
        pub local_dome: [[f32; 4]; 4],
        /// The game's sky fill (`LightingState::ambient_color`), w `daylight`.
        pub local_sky: [f32; 4],
        /// Eye to the moon's centre in body space, metres; w its radius, 0 when its sky disc
        /// is not drawn. The globe leaves a nearer moon's disc to the sky pass (`planet::moon_disc`).
        pub moon_disc: [f32; 4],
        /// Camera-relative body-space view-projection with reverse-Z.
        pub view_proj: [[f32; 4]; 4],
    }
}
const _: [(); 240] = [(); std::mem::size_of::<GlobeUniform>()];

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct TileInstance {
    /// Tile centre minus eye, f32 after the f64 subtraction.
    pub origin_body: [f32; 4],
    pub chart_min: [f32; 2],
    pub cell_m: f32,
    pub face: u32,
    /// Face-local chart point of the tile centre, folded at height 0 by the shader.
    pub centre: [f32; 2],
    pub slot: u32,
    pub pad: u32,
    /// Draw-instance indices plus one, for west/east/north/south edge owners.
    pub edges: [u32; 4],
}
const _: [(); 64] = [(); std::mem::size_of::<TileInstance>()];

fn edge_links(ids: &[TileId], out: &mut Vec<[u32; 4]>) {
    let active: HashMap<_, _> = ids.iter().enumerate().map(|(i, id)| (*id, i as u32 + 1)).collect();
    let half = chart::HALF_M;
    out.clear();
    for id in ids {
        let min = id.chart_min();
        let max = id.chart_max();
        let mid = (min + max) * 0.5;
        let inset = id.cell_m() * 0.25;
        let probes = [DVec2::new(min.x - inset, mid.y), DVec2::new(max.x + inset, mid.y),
            DVec2::new(mid.x, min.y - inset), DVec2::new(mid.x, max.y + inset)];
        out.push(probes.map(|p| {
            let (face, local) = if p.abs().max_element() > half {
                let face = engine_core::cube_sphere::Face::ALL[usize::from(id.face)];
                let hit = chart::from_body(chart::to_body(chart::join(face, DVec3::new(p.x, 0.0, p.y))));
                let (face, local) = chart::split(hit);
                (face as u8, DVec2::new(local.x, local.z))
            } else {
                (id.face, p)
            };
            let count = 1u32 << id.level;
            let grid = ((local + DVec2::splat(half)) * (f64::from(count) / (2.0 * half))).floor();
            let mut candidate = TileId { face, level: id.level,
                x: (grid.x as u32).min(count - 1), y: (grid.y as u32).min(count - 1) };
            loop {
                if let Some(&index) = active.get(&candidate) {
                    // Same-resolution neighbours use a canonical owner as
                    // their independently timed parent morphs may differ.
                    return if candidate.level < id.level || candidate < *id { index } else { 0 };
                }
                let Some(parent) = candidate.parent() else { return 0; };
                candidate = parent;
            }
        }));
    }
}

/// Eye in body space and the body-space view-projection for a chart-space camera.
///
/// `projection` is the reverse-Z projection the terrain uses. The chart frame maps the
/// camera's east/up/north axes to body space, so the camera keeps its local heading.
/// `up` is the camera's world-axes up (gravity frame and roll included), the
/// same vector the terrain view uses, so the globe turns with the sky and HUD.
pub fn body_view_proj(eye_chart_m: DVec3, forward: Vec3, up: Vec3, projection: Mat4) -> (DVec3, Mat4) {
    let frame = chart::frame(eye_chart_m);
    let to_body = Mat3::from_cols(frame.x_axis.as_vec3(), frame.y_axis.as_vec3(), frame.z_axis.as_vec3());
    let forward_body = (to_body * forward).normalize();
    let up_body = to_body * up;
    let view = glam::camera::rh::view::look_to_mat4(Vec3::ZERO, forward_body, up_body);
    (chart::to_body(eye_chart_m), projection * view)
}

use crate::render::pipeline_cache::TIER_DEFERRED;

/// Startup-ledger label for the globe tile pipeline.
const GLOBE_LABEL: &str = "globe tiles";
/// Startup-ledger label for the globe shell pipeline.
const SHELL_LABEL: &str = "globe shell";
/// Startup-ledger label for the globe cover handoff pipeline.
const HANDOFF_LABEL: &str = "globe cover handoff";

/// Globe shader module, compiled once by whichever globe pipeline build needs
/// it first (startup by default; prewarm worker or first draw when deferred).
#[derive(Clone)]
struct GlobeShader(std::sync::Arc<std::sync::OnceLock<wgpu::ShaderModule>>, wgpu::Device);

impl GlobeShader {
    fn get(&self) -> &wgpu::ShaderModule {
        self.0.get_or_init(|| self.1.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("globe shader"),
            source: wgpu::ShaderSource::Wgsl(crate::shader_sources::globe_shader_source_for_filtering(
                self.1.features().contains(wgpu::Features::FLOAT32_FILTERABLE)).into()),
        }))
    }
}

/// The `--lazy-globe-tile-pipelines` launch flag leaves the globe shader and its
/// tile, shell and handoff pipelines unbuilt until the first globe draw. Off by
/// default (startup build as before); parsed once. The shared
/// `--lazy-secondary-pipelines` flag turns it on too (surface spawns below the
/// altitude transition never compile the globe pipelines).
pub(crate) fn lazy_globe_tile_pipelines() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::args().any(|arg| arg == "--lazy-globe-tile-pipelines")
            || crate::render::pipeline_cache::lazy_secondary_pipelines()
    })
}

/// Counts a deferred globe pipeline built at its first draw (startup ledger).
fn note_lazy_built() {
    if lazy_globe_tile_pipelines() {
        crate::render::pipeline_cache::note_lazy_secondary_built();
    }
}

/// The `--lazy-globe-shell-pipeline` launch flag leaves only the cloud shell
/// pipeline unbuilt until the first shell draw (ground spawns may never draw it).
/// Off by default (startup build as before); parsed once.
pub(crate) fn lazy_globe_shell_pipeline() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|arg| arg == "--lazy-globe-shell-pipeline"))
}

/// Counts the shell pipeline built at first draw when only the shell flag deferred it.
fn note_lazy_shell_built() {
    if lazy_globe_shell_pipeline() && !lazy_globe_tile_pipelines() {
        crate::render::pipeline_cache::note_lazy_secondary_built();
    }
}

pub struct Globe {
    /// Built at startup, or on the first globe draw with `--defer-pipelines`.
    pipeline: std::sync::OnceLock<wgpu::RenderPipeline>,
    /// Built at startup, or on the first cover handoff draw with `--defer-pipelines`.
    handoff_pipeline: std::sync::OnceLock<wgpu::RenderPipeline>,
    /// Device, layout, shader and colour format for a deferred handoff build.
    handoff_build: (wgpu::Device, wgpu::PipelineLayout, GlobeShader, wgpu::TextureFormat),
    handoff_layout: wgpu::BindGroupLayout,
    handoff_phase: wgpu::Buffer,
    /// Built at startup, or on the first shell draw with `--defer-pipelines`.
    shell_pipeline: std::sync::OnceLock<wgpu::RenderPipeline>,
    /// Device, layout, shader and colour format for a deferred shell build.
    shell_build: (wgpu::Device, wgpu::PipelineLayout, GlobeShader, wgpu::TextureFormat),
    /// `--lazy-globe-shell-pipeline` worker build in flight (pipeline, build ms).
    shell_warm: Option<std::sync::mpsc::Receiver<(wgpu::RenderPipeline, f64)>>,
    /// The worker build was started once; the draw-time build covers a failure.
    shell_warm_spawned: bool,
    shell: ShellResources,
    /// Faces baked at least once; ready faces can draw while others are pending.
    shell_faces: u8,
    draw_shell: bool,
    bind_group: wgpu::BindGroup,
    uniform: wgpu::Buffer,
    mask: wgpu::Buffer,
    uploaded_mask: GlobeMask,
    instances: wgpu::Buffer,
    indices: wgpu::Buffer,
    low_power_indices: wgpu::Buffer,
    shell_indices: wgpu::Buffer,
    tiles: TilePool,
    draw_count: u32,
    low_power_grid: bool,
    instance_scratch: Vec<TileInstance>,
    draw_ids: Vec<TileId>,
    edge_ids: Vec<TileId>,
    edge_links: Vec<[u32; 4]>,
    morph_started: HashMap<TileId, Instant>,
}

/// Per-frame globe counters for the render stats.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameStats {
    pub uploaded: usize,
    pub dropped: usize,
    pub drawn: usize,
    pub resident: usize,
}

impl Globe {
    /// Builds the pipeline for the terrain pass's two `color_format` targets and reverse-Z depth.
    pub fn new(device: &wgpu::Device, color_format: wgpu::TextureFormat) -> Globe {
        // Default: the shader compiles here as before. With `--defer-pipelines`
        // or `--prewarm-pipelines` the first globe pipeline build compiles it,
        // on the prewarm worker or at the first globe draw.
        let shader = GlobeShader(std::sync::Arc::new(std::sync::OnceLock::new()), device.clone());
        // `--lazy-globe-tile-pipelines` (off by default): skip the shader and the
        // three globe pipelines here; the draw builds each on first use.
        let lazy = lazy_globe_tile_pipelines();
        let eager_tier = |cell: &std::sync::OnceLock<wgpu::RenderPipeline>, label: &str,
                          build: Box<dyn FnOnce() -> wgpu::RenderPipeline + Send>| {
            if lazy {
                crate::render::pipeline_cache::note_lazy_secondary_deferred();
            } else {
                crate::render::pipeline_cache::eager_tier(cell, label, TIER_DEFERRED, build);
            }
        };
        if !lazy && !crate::render::pipeline_cache::defer_pipelines() {
            let _ = shader.get();
        }
        let layout = shell_gpu::bind_group_layout(device);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("globe pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        // Default: all three globe pipelines build here as before. With
        // `--prewarm-pipelines` they queue on prewarm tier 1 (the globe is never
        // in the first frame); with `--defer-pipelines` the draw builds them.
        let pipeline = std::sync::OnceLock::new();
        let (owned_device, owned_layout, owned_shader) = (device.clone(), pipeline_layout.clone(), shader.clone());
        eager_tier(&pipeline, GLOBE_LABEL, Box::new(move ||
            shell_gpu::pipeline(&owned_device, &owned_layout, owned_shader.get(), color_format, false, false)));
        let shell_pipeline = std::sync::OnceLock::new();
        let shell_build = (device.clone(), pipeline_layout.clone(), shader.clone(), color_format);
        let (owned_device, owned_layout, owned_shader) = (device.clone(), pipeline_layout.clone(), shader.clone());
        if lazy_globe_shell_pipeline() && !lazy {
            // Shell-only deferral: the first shell draw builds it (`draw_with_cover`).
            crate::render::pipeline_cache::note_lazy_secondary_deferred();
            crate::render::pipeline_cache::note_lazy_globe_shell_deferred();
        } else {
            eager_tier(&shell_pipeline, SHELL_LABEL, Box::new(move ||
                shell_gpu::pipeline(&owned_device, &owned_layout, owned_shader.get(), color_format, true, false)));
        }
        let handoff_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globe cover handoff layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0, visibility: wgpu::ShaderStages::FRAGMENT, count: None,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, count: None,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None,
                    },
                },
            ],
        });
        let handoff_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("globe cover handoff pipeline layout"),
            bind_group_layouts: &[Some(&layout), Some(&handoff_layout)],
            immediate_size: 0,
        });
        let handoff_pipeline = std::sync::OnceLock::new();
        let handoff_build = (device.clone(), handoff_pipeline_layout.clone(), shader.clone(), color_format);
        let (owned_device, owned_layout, owned_shader) = (device.clone(), handoff_pipeline_layout.clone(), shader.clone());
        eager_tier(&handoff_pipeline, HANDOFF_LABEL, Box::new(move ||
            shell_gpu::pipeline(&owned_device, &owned_layout, owned_shader.get(), color_format, false, true)));
        let handoff_phase = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globe cover handoff phase"), size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shell = ShellResources::new(device, super::shell::shell_resolution());
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globe uniform"),
            size: std::mem::size_of::<GlobeUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let instances = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globe tile instances"),
            // The six shell roots follow the tile instances.
            size: ((MAX_RESIDENT + SHELL_FACES as usize) * std::mem::size_of::<TileInstance>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let index_buffer = |label, indices: &[u16]| {
            wgpu::util::DeviceExt::create_buffer_init(device, &wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: bytemuck::cast_slice(indices),
                usage: wgpu::BufferUsages::INDEX,
            })
        };
        let indices = index_buffer("globe grid indices", &grid_indices(SKIRT_SIDE));
        let mut sparse = grid_indices(LOW_POWER_SIDE);
        let original_axis = |axis: u32| {
            match axis {
                0 => 0,
                x if x == LOW_POWER_SIDE - 1 => SKIRT_SIDE - 1,
                x => 2 * x - 1,
            }
        };
        for index in &mut sparse {
            let i = u32::from(*index);
            *index = (original_axis(i / LOW_POWER_SIDE) * SKIRT_SIDE
                + original_axis(i % LOW_POWER_SIDE)) as u16;
        }
        let low_power_indices = index_buffer("globe low power grid indices", &sparse);
        let shell_indices = index_buffer("globe shell indices", &grid_indices(TILE_SAMPLES));
        // Zeroed: no resident map and no fade, so the globe draws everywhere until `set_mask`.
        let mask = wgpu::util::DeviceExt::create_buffer_init(device, &wgpu::util::BufferInitDescriptor {
            label: Some("globe resident mask"),
            contents: bytemuck::bytes_of(&<GlobeMask as bytemuck::Zeroable>::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let tiles = TilePool::new(device);
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globe bind group"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: instances.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&tiles.height_view) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&tiles.climate_view) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&shell.view) },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::Sampler(&shell.sampler) },
                wgpu::BindGroupEntry { binding: 6, resource: shell.lights.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 7, resource: mask.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 8, resource: shell.blend.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 9, resource: shell.light_groups.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 10, resource: wgpu::BindingResource::TextureView(&shell.planet_depth.view) },
                wgpu::BindGroupEntry { binding: 11, resource: wgpu::BindingResource::TextureView(&shell.noise.view) },
                wgpu::BindGroupEntry { binding: 12, resource: wgpu::BindingResource::Sampler(&shell.noise.sampler) },
                wgpu::BindGroupEntry { binding: 13, resource: wgpu::BindingResource::TextureView(&tiles.normal_view) },
            ],
        });
        Globe { pipeline, handoff_pipeline, handoff_build, handoff_layout, handoff_phase,
            shell_pipeline, shell_build, shell_warm: None, shell_warm_spawned: false, shell, shell_faces: 0, draw_shell: false, bind_group, uniform, mask,
            uploaded_mask: bytemuck::Zeroable::zeroed(), instances, indices, low_power_indices, shell_indices, tiles,
            draw_count: 0, low_power_grid: false, instance_scratch: Vec::with_capacity(MAX_RESIDENT + SHELL_FACES as usize),
            draw_ids: Vec::new(), edge_ids: Vec::new(), edge_links: Vec::new(), morph_started: HashMap::new() }
    }

    /// The only production entry point: evict, upload, then prepare, in that order.
    ///
    /// `keep` is sorted (see `scheduler::keep_set`) and protects tiles from eviction.
    /// A slot freed and refilled after `prepare` would make an instance written this
    /// frame draw another tile's data.
    pub fn frame(
        &mut self,
        queue: &wgpu::Queue,
        incoming: Vec<TileData>,
        selection: &Selection,
        keep: &[TileId],
        eye_body: DVec3,
        uniform: GlobeUniform,
    ) -> FrameStats {
        self.evict_unused(keep, MAX_RESIDENT, incoming.len(), eye_body);
        let dropped = self.upload(queue, &incoming);
        self.prepare(queue, selection, eye_body, uniform);
        FrameStats {
            uploaded: incoming.len() - dropped,
            dropped,
            drawn: self.draw_count as usize,
            resident: self.tiles.resident(),
        }
    }

    /// Returns the number of tiles dropped because the pool was full.
    pub(crate) fn upload(&mut self, queue: &wgpu::Queue, tiles: &[TileData]) -> usize {
        tiles.iter().filter(|tile| !self.tiles.upload(queue, tile)).count()
    }

    pub(crate) fn evict_unused(&mut self, keep: &[TileId], max_resident: usize, incoming: usize, eye_body: DVec3) {
        self.tiles.evict_unused(keep, max_resident, incoming, eye_body);
    }

    /// Uniform buffer and the byte offsets of `GlobeUniform::local_sun` and `local_dome`,
    /// the targets of the sky probe copy.
    pub(crate) fn local_light_slots(&self) -> (&wgpu::Buffer, u64, u64) {
        (&self.uniform, std::mem::offset_of!(GlobeUniform, local_sun) as u64,
            std::mem::offset_of!(GlobeUniform, local_dome) as u64)
    }

    /// Writes the uniform and one instance per resident tile of `selection.draw`.
    pub(crate) fn prepare(&mut self, queue: &wgpu::Queue, selection: &Selection, eye_body: DVec3, uniform: GlobeUniform) {
        self.instance_scratch.clear();
        self.low_power_grid = uniform.flags & LOW_POWER_GRID != 0;
        self.draw_ids.clear();
        let now = Instant::now();
        self.morph_started.retain(|id, _| self.tiles.slot(*id).is_some());
        for id in &selection.draw {
            if self.instance_scratch.len() == MAX_RESIDENT {
                break;
            }
            if let Some(slot) = self.tiles.slot(*id) {
                let mut data = instance(*id, slot, eye_body);
                let started = *self.morph_started.entry(*id).or_insert(now);
                if let Some(parent_slot) = id.parent().and_then(|p| self.tiles.slot(p)) {
                    let t = (now.duration_since(started).as_secs_f32()/MORPH_SECONDS).clamp(0.0,1.0);
                    data.origin_body[3] = (t*t*(3.0-2.0*t))
                        * super::scheduler::detail_factor(*id,eye_body,f64::from(uniform.focal_px)
                            * if (uniform.flags >> 16) & 3 == 1 { 2.0 } else { 1.0 });
                    data.pad = parent_slot + 1;
                }
                self.instance_scratch.push(data);
                self.draw_ids.push(*id);
            }
        }
        if self.edge_ids != self.draw_ids {
            edge_links(&self.draw_ids, &mut self.edge_links);
            self.edge_ids.clone_from(&self.draw_ids);
        }
        for (instance, links) in self.instance_scratch.iter_mut().zip(&self.edge_links) {
            instance.edges = *links;
        }
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&uniform));
        let count = self.instance_scratch.len();
        if count > 0 {
            queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&self.instance_scratch));
        }
        // Leave a metre of slack for the shader's f32 altitude. Shell data
        // still streams below this point for ground shadows and later ascent.
        if lazy_globe_shell_pipeline() {
            let climbing = count > 0 && self.shell_ready()
                && eye_body.length() - f64::from(uniform.radius_m) > super::shell::HANDOFF_M.0 * 0.5;
            self.warm_shell_pipeline(climbing);
        }
        self.draw_shell = count > 0 && self.shell_ready() && crate::render::draw_clouds() && (uniform.flags & 8) == 0
            && eye_body.length() - f64::from(uniform.radius_m) > super::shell::HANDOFF_M.0 - 1.0;
        if self.draw_shell {
            if lazy_globe_shell_pipeline() {
                // Lazy shell: compile at the frame the shell first turns visible,
                // during update rather than while the render pass is recording.
                if self.shell_pipeline.get().is_none() {
                    if let Some(receiver) = self.shell_warm.take() {
                        // The worker is still compiling: wait for that build rather
                        // than compiling a second copy; a dead worker falls through
                        // to the synchronous build below.
                        crate::render::pipeline_cache::note_lazy_globe_shell_warm_late();
                        let waited = Instant::now();
                        if let Ok((built, ms)) = receiver.recv() {
                            crate::render::pipeline_cache::note_lazy_globe_shell_late_wait(
                                waited.elapsed().as_secs_f64() * 1000.0);
                            if self.shell_pipeline.set(built).is_ok() {
                                note_lazy_built();
                                note_lazy_shell_built();
                                if !lazy_globe_tile_pipelines() {
                                    crate::render::pipeline_cache::note_lazy_globe_shell_built(ms);
                                }
                            }
                        }
                    }
                }
                let _ = self.shell_render_pipeline();
            }
            self.instance_scratch.clear();
            self.instance_scratch.extend((0..SHELL_FACES as u8).map(|face| instance(TileId::root(face), 0, eye_body)));
            let shell_offset = (MAX_RESIDENT * std::mem::size_of::<TileInstance>()) as u64;
            queue.write_buffer(&self.instances, shell_offset, bytemuck::cast_slice(&self.instance_scratch));
        }
        self.draw_count = count as u32;
    }

    /// Prevents refinement through several newly visible levels in one frame.
    pub fn can_refine(&self, id: TileId) -> bool {
        id.level == 0 || self.morph_started.get(&id)
            .is_some_and(|start| start.elapsed().as_secs_f32() >= MORPH_SECONDS)
    }

    /// Writes the resident-chunk mask the opaque tiles discard under.
    pub fn set_mask(&mut self, queue: &wgpu::Queue, mask: &GlobeMask) {
        if self.uploaded_mask.coverage != mask.coverage {
            queue.write_buffer(&self.mask, 0, bytemuck::bytes_of(mask));
            self.uploaded_mask = *mask;
        } else if bytemuck::bytes_of(&self.uploaded_mask.params) != bytemuck::bytes_of(&mask.params) {
            let offset = std::mem::offset_of!(GlobeMask, params) as u64;
            queue.write_buffer(&self.mask, offset, bytemuck::bytes_of(&mask.params));
            self.uploaded_mask.params = mask.params;
        }
    }

    /// Uploads finished shell faces; a face from a stale resolution is ignored.
    pub fn upload_shell(&mut self, queue: &wgpu::Queue, bakes: impl IntoIterator<Item = ShellBake>, planet: bool) {
        self.shell.planet_depth.upload_once(queue);
        self.shell.noise.upload_once(queue);
        for bake in bakes {
            let face = bake.face;
            if self.shell.upload_face(queue, bake, planet) {
                self.shell_faces |= 1 << face;
            }
        }
        self.shell.update_blend(queue);
    }

    pub fn shell_upload_bytes(&self, bake: &ShellBake) -> usize { self.shell.upload_bytes(bake) }
    pub fn shell_can_upload(&self, face: u8) -> bool { self.shell.can_upload(face) }
    pub fn set_shell_wind(&mut self, wind: [f32; 2]) { self.shell.set_wind(wind); }
    pub fn set_shell_flow(&mut self, controls: &crate::world::CloudControls, sky_time_s: f32, model_time: f32) {
        self.shell.set_flow(controls, sky_time_s, model_time);
    }
    pub fn set_shell_obstacles(&mut self, weights: Option<std::sync::Arc<[f32]>>) {
        self.shell.set_obstacles(weights);
    }

    /// Returns the light count for `GlobeUniform.eye_body[3]`.
    pub fn upload_lights(&self, queue: &wgpu::Queue, lights: &[Light]) -> u32 {
        self.shell.upload_lights(queue, lights)
    }

    pub fn shell_resolution(&self) -> u32 {
        self.shell.resolution()
    }

    pub fn shell_ready(&self) -> bool {
        self.shell_faces != 0
    }

    pub fn shell_complete(&self) -> bool {
        self.shell_faces == (1 << SHELL_FACES) - 1
    }

    #[cfg(test)]
    pub fn instance_capacity(&self) -> usize {
        self.instance_scratch.capacity()
    }

    #[cfg(test)]
    pub fn free_slots(&self) -> usize {
        self.tiles.free_slots()
    }

    /// Replaces the caller's group 0 and pipeline; the caller rebinds its own afterwards.
    pub fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        self.draw_with_cover(pass, None);
    }

    pub fn bind_cover_handoff(&self, device: &wgpu::Device, queue: &wgpu::Queue,
        depth: &wgpu::TextureView, phase: u32) -> wgpu::BindGroup {
        queue.write_buffer(&self.handoff_phase, 0, bytemuck::cast_slice(&[phase, 0, 0, 0]));
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globe cover handoff"),
            layout: &self.handoff_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(depth) },
                wgpu::BindGroupEntry { binding: 1, resource: self.handoff_phase.as_entire_binding() },
            ],
        })
    }

    /// `--lazy-globe-shell-pipeline`: past half the shell handoff altitude, build
    /// the deferred shell pipeline on a worker thread so the frame the shell first
    /// shows usually finds it ready; collects the finished build. Ground stays
    /// unbuilt. If the worker is late, `shell_render_pipeline` builds it as before.
    fn warm_shell_pipeline(&mut self, climbing: bool) {
        if self.shell_pipeline.get().is_some() {
            self.shell_warm = None;
            return;
        }
        if let Some(receiver) = &self.shell_warm {
            match receiver.try_recv() {
                Ok((built, ms)) => {
                    self.shell_warm = None;
                    if self.shell_pipeline.set(built).is_ok() {
                        note_lazy_built();
                        note_lazy_shell_built();
                        if !lazy_globe_tile_pipelines() {
                            crate::render::pipeline_cache::note_lazy_globe_shell_built(ms);
                        }
                        crate::render::pipeline_cache::note_lazy_globe_shell_warmed();
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.shell_warm = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
            return;
        }
        if !climbing || self.shell_warm_spawned {
            return;
        }
        self.shell_warm_spawned = true;
        let (device, layout, shader, format) = self.shell_build.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new().name("globe shell pipeline".to_owned()).spawn(move || {
            let started = Instant::now();
            let built = shell_gpu::pipeline(&device, &layout, shader.get(), format, true, false);
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            // Worker build: ledger row as `prewarm:` so `ledger_ms` and the worker
            // totals count it, and the synchronous startup list does not.
            crate::render::pipeline_cache::record(&format!("prewarm:{SHELL_LABEL}"), ms);
            let _ = sender.send((built, ms));
        });
        if spawned.is_ok() {
            self.shell_warm = Some(receiver);
        }
    }

    /// The shell pipeline, built here on first use when it was deferred.
    fn shell_render_pipeline(&self) -> &wgpu::RenderPipeline {
        self.shell_pipeline.get_or_init(|| {
            let (device, layout, shader, format) = &self.shell_build;
            note_lazy_built();
            note_lazy_shell_built();
            let started = Instant::now();
            let built = crate::render::pipeline_cache::timed(SHELL_LABEL, true,
                || shell_gpu::pipeline(device, layout, shader.get(), *format, true, false));
            if lazy_globe_shell_pipeline() && !lazy_globe_tile_pipelines() {
                crate::render::pipeline_cache::note_lazy_globe_shell_built(
                    started.elapsed().as_secs_f64() * 1000.0);
            }
            built
        })
    }

    pub fn draw_with_cover<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, handoff: Option<&'a wgpu::BindGroup>) {
        if self.draw_count == 0 {
            return;
        }
        if let Some(binding) = handoff {
            let handoff_pipeline = self.handoff_pipeline.get_or_init(|| {
                let (device, layout, shader, format) = &self.handoff_build;
                note_lazy_built();
                crate::render::pipeline_cache::timed(HANDOFF_LABEL, true,
                    || shell_gpu::pipeline(device, layout, shader.get(), *format, false, true))
            });
            pass.set_pipeline(handoff_pipeline);
            pass.set_bind_group(1, binding, &[]);
        } else {
            let pipeline = self.pipeline.get_or_init(|| {
                let (device, layout, shader, format) = &self.shell_build;
                note_lazy_built();
                crate::render::pipeline_cache::timed(GLOBE_LABEL, true,
                    || shell_gpu::pipeline(device, layout, shader.get(), *format, false, false))
            });
            pass.set_pipeline(pipeline);
        }
        pass.set_bind_group(0, &self.bind_group, &[]);
        let (indices, count) = if self.low_power_grid {
            (&self.low_power_indices, LOW_POWER_INDEX_COUNT)
        } else {
            (&self.indices, TILE_INDEX_COUNT)
        };
        pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint16);
        pass.draw_indexed(0..count, 0, 0..self.draw_count);
        if self.draw_shell {
            let first = MAX_RESIDENT as u32;
            pass.set_pipeline(self.shell_render_pipeline());
            pass.set_index_buffer(self.shell_indices.slice(..), wgpu::IndexFormat::Uint16);
            for face in 0..SHELL_FACES {
                if self.shell_faces & (1 << face) != 0 {
                    pass.draw_indexed(0..SHELL_INDEX_COUNT, 0, first + face..first + face + 1);
                }
            }
        }
    }

    /// Drops every resident tile and shell face, as for a different world.
    pub fn clear(&mut self) {
        self.tiles.clear();
        self.morph_started.clear();
        self.edge_ids.clear();
        self.edge_links.clear();
        self.shell_faces = 0;
        self.draw_shell = false;
        self.shell.clear_history();
        self.draw_count = 0;
    }

    pub fn resident(&self) -> usize {
        self.tiles.resident()
    }

    pub fn resident_contains(&self, id: TileId) -> bool {
        self.tiles.slot(id).is_some()
    }
}
