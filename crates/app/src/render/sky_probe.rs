//! Per-frame sky and sun terms for terrain shading (`SkyProbe` in
//! `atmosphere_runtime_shared.wgsl`).
//!
//! The terrain fragment shader used to evaluate seven sky colours and sun
//! transmittances whose inputs are the same for every pixel: five
//! `atmosphere_color` calls and two transmittance lookups, each several LUT
//! reads. A one-thread compute pass now evaluates them with the same functions,
//! and the result is copied into a uniform in the atmosphere bind group. On an
//! Intel UHD 770 at 1280x720 this was about a quarter of the terrain pass.
use wgpu::util::DeviceExt;

/// `array<vec4<f32>, 8>`.
pub(super) const SKY_PROBE_BYTES: u64 = 8 * 16;

pub(super) struct SkyProbe {
    /// Written by the compute pass; never bound where it is also read.
    output: wgpu::Buffer,
    output_bind_group: wgpu::BindGroup,
    /// Set at construction, or on first record when the build was queued for
    /// the prewarm worker under `--defer-atmosphere-pipelines`.
    pipeline: std::sync::OnceLock<wgpu::ComputePipeline>,
    /// Inline fallback for a deferred build the worker has not finished.
    source: SkyProbeSource,
}

/// Prewarm job label for the deferred sky probe pipeline.
const SKY_PROBE_PIPELINE_LABEL: &str = "sky probe pipeline";

/// What the sky probe pipeline build needs, cloneable into a prewarm job.
#[derive(Clone)]
struct SkyProbeSource {
    device: wgpu::Device,
    layout: wgpu::PipelineLayout,
    cache: Option<wgpu::PipelineCache>,
    /// Shared lazy module slot when the build is deferred (prewarm or first
    /// record), so the ledger counts and times it; `None` compiles inline as before.
    module: Option<super::pipeline_cache::LazyShaderModule>,
}

impl SkyProbeSource {
    fn build(&self) -> wgpu::ComputePipeline {
        let direct;
        let module = match &self.module {
            Some(lazy) => lazy.get(&self.device),
            None => {
                direct = self.device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("sky probe shader"),
                    source: wgpu::ShaderSource::Wgsl(
                        crate::shader_sources::sky_probe_shader_source().into(),
                    ),
                });
                &direct
            }
        };
        super::frame_pacer::time_pipeline(SKY_PROBE_PIPELINE_LABEL, || self.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("sky probe pipeline"),
            layout: Some(&self.layout),
            module,
            entry_point: Some("cs_sky_probe"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: self.cache.as_ref(),
        }))
    }
}

impl SkyProbe {
    /// The uniform the atmosphere bind group exposes as `sky_probe`.
    pub(super) fn create_uniform(device: &wgpu::Device) -> wgpu::Buffer {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("sky probe uniform"),
            contents: &[0; SKY_PROBE_BYTES as usize],
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        })
    }

    pub(super) fn new(
        device: &wgpu::Device,
        camera_layout: &wgpu::BindGroupLayout,
        lighting_layout: &wgpu::BindGroupLayout,
        atmosphere_layout: &wgpu::BindGroupLayout,
        pipeline_cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sky probe output"),
            size: SKY_PROBE_BYTES,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let output_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sky probe output layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(SKY_PROBE_BYTES),
                },
                count: None,
            }],
        });
        let output_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sky probe output bind group"),
            layout: &output_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: output.as_entire_binding(),
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sky probe pipeline layout"),
            bind_group_layouts: &[Some(camera_layout), Some(lighting_layout), Some(atmosphere_layout), Some(&output_layout)],
            immediate_size: 0,
        });
        let lazy = crate::render::pipeline_cache::lazy_sky_compute_pipelines();
        let defer = !lazy && crate::render::pipeline_cache::defer_atmosphere_pipelines();
        // Deferred builds share one lazy module slot (prewarm job and inline
        // fallback alike); the eager default keeps the direct compile.
        let module = (lazy || defer).then(|| {
            crate::render::pipeline_cache::LazyShaderModule::pending_owned(
                "sky probe shader",
                crate::shader_sources::sky_probe_shader_source(),
            )
        });
        let source = SkyProbeSource { device: device.clone(), layout, cache: pipeline_cache.cloned(), module };
        let pipeline = std::sync::OnceLock::new();
        let job = source.clone();
        let queued = defer
            && crate::render::pipeline_cache::queue_first_tier(SKY_PROBE_PIPELINE_LABEL, move || job.build());
        if queued {
            crate::render::pipeline_cache::note_sky_probe_deferred();
            crate::render::pipeline_cache::note_deferred_shader_module();
        } else if lazy {
            // `--lazy-sky-compute-pipelines`: `pipeline()` builds inline on first record.
            crate::render::pipeline_cache::note_deferred_shader_module();
        } else {
            // Timed under the deferred label so startup A/B runs see the synchronous cost.
            let eager = SkyProbeSource { module: None, ..source.clone() };
            let built = crate::render::pipeline_cache::timed(SKY_PROBE_PIPELINE_LABEL, false, || eager.build());
            let _ = pipeline.set(built);
        }
        Self { output, output_bind_group, pipeline, source }
    }

    /// The pipeline, claiming a deferred build on first use: the finished
    /// prewarm job, else an inline build so the first frame still probes.
    fn pipeline(&self) -> &wgpu::ComputePipeline {
        self.pipeline.get_or_init(|| {
            let prewarmed = crate::render::pipeline_cache::poll_prewarmed::<wgpu::ComputePipeline>(SKY_PROBE_PIPELINE_LABEL);
            let inline = prewarmed.is_none();
            let built = prewarmed.unwrap_or_else(|| {
                crate::render::pipeline_cache::timed(SKY_PROBE_PIPELINE_LABEL, true, || self.source.build())
            });
            crate::render::pipeline_cache::note_sky_probe_claimed(inline);
            built
        })
    }

    /// Evaluate this frame's terms and publish them to `uniform`. Record after
    /// the frame's camera and lighting writes and before any terrain draw.
    /// Copies `count` consecutive vec4 terms of the probe output (`SKY_PROBE_*` in atmosphere_runtime_shared.wgsl).
    pub(super) fn copy_terms(&self, encoder: &mut wgpu::CommandEncoder, first: u64, count: u64, target: &wgpu::Buffer, offset: u64) {
        encoder.copy_buffer_to_buffer(&self.output, first * 16, target, offset, count * 16);
    }

    pub(super) fn record(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        camera: &wgpu::BindGroup,
        lighting: &wgpu::BindGroup,
        atmosphere: &wgpu::BindGroup,
        uniform: &wgpu::Buffer,
        timestamps: Option<wgpu::ComputePassTimestampWrites<'_>>,
    ) {
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("sky probe pass"),
                timestamp_writes: timestamps,
            });
            pass.set_pipeline(self.pipeline());
            pass.set_bind_group(0, camera, &[]);
            pass.set_bind_group(1, lighting, &[]);
            pass.set_bind_group(2, atmosphere, &[]);
            pass.set_bind_group(3, &self.output_bind_group, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&self.output, 0, uniform, 0, SKY_PROBE_BYTES);
    }
}
