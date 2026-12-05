//! Shared HDR scene resolve. Tone mapping happens after sky/cloud/terrain
//! composition; optional edge antialiasing and UI follow at native resolution.
pub(super) const SCENE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

pub(super) struct PostProcess {
    pub scene: wgpu::TextureView,
    /// Scene size: the HDR target and depth are this big.
    size: (u32, u32),
    /// Window size: the resolve and present passes write at this size.
    surface_size: (u32, u32),
    format: wgpu::TextureFormat,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Scaled and native resolve pipelines: built at init, or on their first
    /// draw with `--defer-pipelines` (only one of them runs per render scale).
    pipeline: std::sync::OnceLock<wgpu::RenderPipeline>,
    native_pipeline: std::sync::OnceLock<wgpu::RenderPipeline>,
    /// Resolve module: compiled at init, or on the first resolve draw when both
    /// `--defer-pipelines` and `--defer-shader-modules` are set.
    resolve_build: (wgpu::PipelineLayout, super::pipeline_cache::LazyShaderModule),
    reference_resolve: bool,
    params: wgpu::Buffer,
    last_settings: Option<[f32; 44]>,
    // Scene and depth views share the resize lifetime. Uniform writes do not
    // change their bindings, nor does the acquired swapchain target.
    inputs: Option<wgpu::BindGroup>,
    present_layout: wgpu::BindGroupLayout,
    present_params: wgpu::Buffer,
    last_present: Option<[f32; 4]>,
    blue_noise_view: wgpu::TextureView,
    /// Built at init, or on first pixel-style present with `--defer-pipelines`
    /// (prewarmed after frame 1 with `--prewarm-pipelines`).
    present_pipeline: std::sync::OnceLock<wgpu::RenderPipeline>,
    present_build: (wgpu::Device, wgpu::PipelineLayout, super::pipeline_cache::LazyShaderModule, wgpu::TextureFormat),
    output_tex: Option<wgpu::Texture>,
    output_view: Option<wgpu::TextureView>,
    output_size: (u32, u32),
    present_bind_group: Option<wgpu::BindGroup>,
    /// Scene exposure meter (exposure_meter.wgsl): resolve binding 5 reads
    /// `meter_gain`, copied each metered frame from the compute `meter_state`.
    meter: Meter,
}

/// Fraction of the way the metered gain moves toward its goal each frame.
const METER_ADAPT_PER_FRAME: f32 = 0.04;
/// Adaptation advances in fixed steps of this rate (per second), so the meter
/// settles in the same time at 30, 60 or 144 frames per second.
const METER_STEP_HZ: f32 = 60.0;
/// Most fixed steps one frame may apply, so a hitch does not snap the gain.
const METER_MAX_STEPS: f32 = 8.0;
/// Metered gain range around the analytic exposure at full daylight.
const METER_GAIN_RANGE: (f32, f32) = (0.5, 2.5);

struct Meter {
    gain: wgpu::Buffer,
    state: wgpu::Buffer,
    params: wgpu::Buffer,
    layout: wgpu::BindGroupLayout,
    pipeline: std::sync::OnceLock<wgpu::ComputePipeline>,
    inputs: Option<wgpu::BindGroup>,
    active: bool,
    last_params: Option<[f32; 8]>,
    /// When the meter last ran; converts the frame time into fixed steps.
    last_run: Option<std::time::Instant>,
}

impl Meter {
    fn new(device: &wgpu::Device) -> Self {
        use wgpu::util::DeviceExt;
        let unit = [1.0f32, 0.0, 0.0, 0.0];
        let gain = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("scene exposure meter gain"),
            contents: bytemuck::cast_slice(&unit),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let state = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("scene exposure meter state"),
            contents: bytemuck::cast_slice(&unit),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
        });
        let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("scene exposure meter params"),
            contents: bytemuck::cast_slice(&[0.0f32; 8]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let texture = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture { sample_type, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        };
        let buffer = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("scene exposure meter layout"),
            entries: &[
                texture(0, wgpu::TextureSampleType::Float { filterable: false }),
                texture(1, wgpu::TextureSampleType::Depth),
                buffer(2, wgpu::BufferBindingType::Uniform),
                buffer(3, wgpu::BufferBindingType::Storage { read_only: false }),
            ],
        });
        Self { gain, state, params, layout, pipeline: std::sync::OnceLock::new(), inputs: None, active: false, last_params: None, last_run: None }
    }

    /// Meters the HDR scene before the resolve. Off (debug view, locked review
    /// exposure, lean tier) restores a gain of exactly 1, the analytic path.
    /// Below the horizon the gain range closes to 1 so night and blue hour keep
    /// the analytic exposure.
    fn run(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::TextureView, depth: &wgpu::TextureView, settings: &[f32; 44], enabled: bool) {
        if !enabled {
            if self.active {
                let unit = [1.0f32, 0.0, 0.0, 0.0];
                queue.write_buffer(&self.gain, 0, bytemuck::cast_slice(&unit));
                queue.write_buffer(&self.state, 0, bytemuck::cast_slice(&unit));
                self.active = false;
            }
            self.last_run = None;
            return;
        }
        self.active = true;
        // Whole and partial fixed steps since the last metered frame; the first
        // frame takes one step. Compounding keeps 60 fps exactly as before.
        let now = std::time::Instant::now();
        let steps = self
            .last_run
            .map_or(1.0, |last| now.saturating_duration_since(last).as_secs_f32() * METER_STEP_HZ)
            .clamp(0.0, METER_MAX_STEPS);
        self.last_run = Some(now);
        let adapt = 1.0 - (1.0 - METER_ADAPT_PER_FRAME).powf(steps);
        // settings[42]: sun elevation sine (ResolveParams.horizon.z).
        let day = ((settings[42] + 0.05) / 0.2).clamp(0.0, 1.0);
        let day = day * day * (3.0 - 2.0 * day);
        let params = [
            settings[0],
            adapt,
            1.0 + (METER_GAIN_RANGE.0 - 1.0) * day,
            1.0 + (METER_GAIN_RANGE.1 - 1.0) * day,
            // settings[35]: reverse-Z depth of a point 64 m ahead
            // (ResolveParams.sun.w); the meter fades hazy far land by distance.
            settings[35].max(0.0),
            0.0,
            0.0,
            0.0,
        ];
        if self.last_params != Some(params) {
            queue.write_buffer(&self.params, 0, bytemuck::cast_slice(&params));
            self.last_params = Some(params);
        }
        if self.inputs.is_none() {
            self.inputs = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("scene exposure meter inputs"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(scene) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(depth) },
                    wgpu::BindGroupEntry { binding: 2, resource: self.params.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 3, resource: self.state.as_entire_binding() },
                ],
            }));
        }
        let Some(inputs) = self.inputs.as_ref() else { return };
        let layout = &self.layout;
        let pipeline = self.pipeline.get_or_init(|| {
            // Always built on first metered frame; its compile ms goes to the startup ledger.
            let started = std::time::Instant::now();
            let _timer = super::pipeline_cache::FirstUseTimer(started, super::pipeline_cache::note_exposure_meter_built);
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("scene exposure meter shader"),
                source: wgpu::ShaderSource::Wgsl(crate::shader_sources::EXPOSURE_METER_SHADER.into()),
            });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("scene exposure meter pipeline layout"),
                bind_group_layouts: &[Some(layout)],
                immediate_size: 0,
            });
            // Timed in the pipeline ledger; the disk cache (Vulkan only) lets warm
            // launches skip the driver compile. No cache keeps the old path.
            super::frame_pacer::time_pipeline("scene exposure meter pipeline", || {
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some("scene exposure meter pipeline"),
                    layout: Some(&pipeline_layout),
                    module: &module,
                    entry_point: Some("cs_meter"),
                    compilation_options: Default::default(),
                    cache: super::pipeline_cache::shared_cache(),
                })
            })
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("scene exposure meter pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, inputs, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&self.state, 0, &self.gain, 0, 16);
    }
}

const PRESENT_LABEL: &str = "pixel resolve present pipeline";

/// The pixel-style upscale present pipeline; shared by the eager build at init
/// and the deferred or prewarmed build, so all three use one descriptor.
fn build_present_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
    cache: Option<&wgpu::PipelineCache>,
) -> wgpu::RenderPipeline {
    super::frame_pacer::time_pipeline(PRESENT_LABEL, || device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(PRESENT_LABEL),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache,
    }))
}

/// The scene resolve pipeline for one fragment entry point; shared by the
/// constructor and the development reload so both build the same descriptor.
fn resolve_pipeline(
    device: &wgpu::Device,
    pipeline_layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    entry: &str,
    format: wgpu::TextureFormat,
    pipeline_cache: Option<&wgpu::PipelineCache>,
) -> wgpu::RenderPipeline {
    let reference_offset = std::env::args().any(|arg| arg == "--benchmark-reference-pixel-centres");
    let resolve_constants = [
        ("REFERENCE_RESOLVE_OFFSET", if reference_offset { 1.0 } else { 0.0 }),
    ];
    super::frame_pacer::time_pipeline(entry, || device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("scene antialiasing pipeline"),
        layout: Some(pipeline_layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(entry),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: &resolve_constants,
                ..Default::default()
            },
            targets: &[Some(wgpu::ColorTargetState {
                // Keep the stylistic grade in linear 16-bit float. The
                // present pass owns the only 8-bit write and dither, at
                // native resolution.
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: pipeline_cache,
    }))
}

impl PostProcess {
    /// Development reload: rebuilds both resolve pipelines from `source` inside a
    /// validation scope. On any error the old pipelines stay and the text is returned.
    pub fn reload_shader(&mut self, device: &wgpu::Device, source: String) -> Result<(), String> {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("scene antialiasing shader (reloaded)"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("scene antialiasing pipeline layout (reloaded)"),
            bind_group_layouts: &[Some(&self.layout)],
            immediate_size: 0,
        });
        let pipeline = resolve_pipeline(device, &pipeline_layout, &shader, "fs_main", SCENE_FORMAT, None);
        let native_pipeline = resolve_pipeline(device, &pipeline_layout, &shader, "fs_native", self.format, None);
        if let Some(error) = pollster::block_on(scope.pop()) {
            return Err(error.to_string());
        }
        self.pipeline = std::sync::OnceLock::from(pipeline);
        self.native_pipeline = std::sync::OnceLock::from(native_pipeline);
        self.resolve_build = (pipeline_layout, super::pipeline_cache::LazyShaderModule::ready(
            "scene antialiasing shader (reloaded)", crate::shader_sources::POSTPROCESS_SHADER, shader));
        Ok(())
    }

    pub fn new(
        device: &wgpu::Device,
        config: &wgpu::SurfaceConfiguration,
        blue_noise_view: &wgpu::TextureView,
        pipeline_cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("scene antialiasing layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                // Reverse-Z scene depth for screen-space ambient occlusion.
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                // Scene-metered exposure gain (vec4, x used).
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("scene antialiasing sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        // VOXEL_PARALLEL_SHADER_MODULES=1 compiles the resolve and present modules as
        // one joined batch; off (default) keeps the two sequential calls below.
        // With --defer-pipelines and --defer-shader-modules both set, the resolve
        // module (owned only by the lazily built resolve pipelines) compiles on
        // first resolve draw; the present module keeps its own path below.
        const RESOLVE_LABEL: &str = "scene antialiasing shader";
        let lazy_resolve_module = super::pipeline_cache::defer_pipelines()
            && super::pipeline_cache::defer_shader_modules();
        // --lazy-postprocess-pipelines alone: resolve module + pipelines wait for
        // the first resolve draw; the present module and pipeline stay eager.
        let lazy_post = super::pipeline_cache::lazy_postprocess_pipelines()
            && !super::pipeline_cache::defer_pipelines();
        let pair = if lazy_resolve_module || lazy_post { None } else {
            super::pipeline_cache::compile_module_pair(
                device,
                (RESOLVE_LABEL, crate::shader_sources::POSTPROCESS_SHADER),
                ("pixel resolve present shader", crate::shader_sources::PRESENT_SHADER),
            )
        };
        let (shader, early_present) = match pair {
            Some((shader, present)) => (super::pipeline_cache::LazyShaderModule::ready(
                RESOLVE_LABEL, crate::shader_sources::POSTPROCESS_SHADER, shader), Some(present)),
            None if lazy_resolve_module => (super::pipeline_cache::LazyShaderModule::new(
                device, RESOLVE_LABEL, crate::shader_sources::POSTPROCESS_SHADER), None),
            None if lazy_post => (super::pipeline_cache::LazyShaderModule::deferred(
                RESOLVE_LABEL, crate::shader_sources::POSTPROCESS_SHADER), None),
            None => (super::pipeline_cache::LazyShaderModule::ready(
                RESOLVE_LABEL, crate::shader_sources::POSTPROCESS_SHADER,
                device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some(RESOLVE_LABEL),
                    source: wgpu::ShaderSource::Wgsl(crate::shader_sources::POSTPROCESS_SHADER.into()),
                })), None),
        };
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("scene antialiasing pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = std::sync::OnceLock::new();
        let native_pipeline = std::sync::OnceLock::new();
        if super::pipeline_cache::defer_pipelines() || lazy_post {
            super::pipeline_cache::note_post_resolve_deferred();
            super::pipeline_cache::note_post_resolve_deferred();
            // --lazy-postprocess-pipelines with --prewarm-pipelines: queue both
            // resolve pipelines (labels match the draw site's `timed` lookup) on
            // the deferred prewarm tier; the draw site still builds on a miss.
            if super::pipeline_cache::lazy_postprocess_pipelines() && super::pipeline_cache::prewarm_pipelines() {
                for (cell, entry, format, label) in [
                    (&pipeline, "fs_main", SCENE_FORMAT, "scene resolve scaled pipeline"),
                    (&native_pipeline, "fs_native", config.format, "scene resolve native pipeline"),
                ] {
                    let (owned_device, owned_layout, owned_shader) =
                        (device.clone(), pipeline_layout.clone(), shader.clone());
                    super::pipeline_cache::eager_tier(cell, label, super::pipeline_cache::TIER_DEFERRED, move || {
                        let begin = std::time::Instant::now();
                        // Shared disk cache, so the prewarmed resolve persists like the eager one.
                        let built = resolve_pipeline(&owned_device, &owned_layout, owned_shader.get(&owned_device), entry, format,
                            super::pipeline_cache::shared_cache());
                        super::pipeline_cache::note_post_resolve_prewarmed(begin.elapsed().as_secs_f64() * 1000.0);
                        built
                    });
                }
            }
        } else {
            let begin = std::time::Instant::now();
            let module = shader.get(device);
            let make_pipeline = |entry, format| resolve_pipeline(device, &pipeline_layout, module, entry, format, pipeline_cache);
            let (main_p, native_p) = std::thread::scope(|s| {
                let h = s.spawn(|| make_pipeline("fs_native", config.format));
                let m = make_pipeline("fs_main", SCENE_FORMAT);
                (m, h.join().unwrap_or_else(|p| std::panic::resume_unwind(p)))
            });
            let _ = pipeline.set(main_p);
            let _ = native_pipeline.set(native_p);
            // Default-path resolve baseline for the lazy A/B (profiling only).
            super::pipeline_cache::note_post_resolve_eager(2, begin.elapsed().as_secs_f64() * 1000.0);
        }
        let resolve_build = (pipeline_layout, shader);
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("HDR resolve exposure saturation AA debug + pixel style + magic"),
            // 44 f32: ResolveParams in postprocess.wgsl (eleven vec4s).
            size: 176,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let scene = Self::target(device, config);

        // The resolve writes one texel per art pixel. A nearest-neighbour pass
        // then upscales that small target to the surface. This costs one ninth
        // of the old full-resolution multi-tap bloom at 3x, while producing
        // exact square pixels instead of sampling the scene at native rate and
        // discarding most of the result.
        let present_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pixel resolve present layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let present_params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pixel resolve present scale"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // With --defer-pipelines and --defer-shader-modules both set, the present
        // module also compiles on first use (prewarm job or first pixel present).
        const PRESENT_SHADER_LABEL: &str = "pixel resolve present shader";
        // --lazy-postprocess-render-pipelines: the present module and pipeline
        // also wait for the first present draw (built there via the disk cache).
        let lazy_present = lazy_post && super::pipeline_cache::lazy_postprocess_render_pipelines();
        let present_shader = match early_present {
            Some(present) => super::pipeline_cache::LazyShaderModule::ready(
                PRESENT_SHADER_LABEL, crate::shader_sources::PRESENT_SHADER, present),
            None if lazy_resolve_module => super::pipeline_cache::LazyShaderModule::new(
                device, PRESENT_SHADER_LABEL, crate::shader_sources::PRESENT_SHADER),
            None if lazy_present => super::pipeline_cache::LazyShaderModule::deferred(
                PRESENT_SHADER_LABEL, crate::shader_sources::PRESENT_SHADER),
            None => super::pipeline_cache::LazyShaderModule::ready(
                PRESENT_SHADER_LABEL, crate::shader_sources::PRESENT_SHADER,
                device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some(PRESENT_SHADER_LABEL),
                    source: wgpu::ShaderSource::Wgsl(crate::shader_sources::PRESENT_SHADER.into()),
                })),
        };
        let present_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("pixel resolve present pipeline layout"),
                bind_group_layouts: &[Some(&present_layout)],
                immediate_size: 0,
            });
        let present_pipeline = std::sync::OnceLock::new();
        if super::pipeline_cache::defer_pipelines() {
            let (owned_device, owned_layout, owned_shader, format) =
                (device.clone(), present_pipeline_layout.clone(), present_shader.clone(), config.format);
            super::pipeline_cache::note_present_deferred();
            super::pipeline_cache::eager(&present_pipeline, PRESENT_LABEL, move || {
                // Runs only on the prewarm worker (defer is on), so it counts as prewarmed.
                let begin = std::time::Instant::now();
                // Shared disk cache, so a prewarmed present persists like the eager one.
                let built = build_present_pipeline(&owned_device, &owned_layout, owned_shader.get(&owned_device), format,
                    super::pipeline_cache::shared_cache());
                super::pipeline_cache::note_present_prewarmed(begin.elapsed().as_secs_f64() * 1000.0);
                built
            });
        } else if lazy_present {
            // Draw site builds it on first present (timed lazy, shared disk cache).
            super::pipeline_cache::note_present_deferred();
            // With --prewarm-pipelines too: queue it on the deferred prewarm tier
            // like the lazy resolve pair; the draw site still builds on a miss.
            if super::pipeline_cache::prewarm_pipelines() {
                let (owned_device, owned_layout, owned_shader, format) =
                    (device.clone(), present_pipeline_layout.clone(), present_shader.clone(), config.format);
                super::pipeline_cache::eager_tier(&present_pipeline, PRESENT_LABEL, super::pipeline_cache::TIER_DEFERRED, move || {
                    let begin = std::time::Instant::now();
                    let built = build_present_pipeline(&owned_device, &owned_layout, owned_shader.get(&owned_device), format,
                        super::pipeline_cache::shared_cache());
                    super::pipeline_cache::note_present_prewarmed(begin.elapsed().as_secs_f64() * 1000.0);
                    built
                });
            }
        } else {
            let begin = std::time::Instant::now();
            let _ = present_pipeline.set(build_present_pipeline(
                device, &present_pipeline_layout, present_shader.get(device), config.format, pipeline_cache));
            // Default-path baseline for the lazy A/B (profiling only).
            super::pipeline_cache::note_present_eager(begin.elapsed().as_secs_f64() * 1000.0);
        }
        let present_build = (device.clone(), present_pipeline_layout, present_shader, config.format);

        Self {
            scene,
            size: super::scene_dims(config.width, config.height),
            surface_size: (config.width.max(1), config.height.max(1)),
            format: config.format,
            layout,
            sampler,
            pipeline,
            native_pipeline,
            resolve_build,
            reference_resolve: std::env::args().any(|arg| arg == "--benchmark-reference-resolve"),
            params,
            last_settings: None,
            inputs: None,
            present_layout,
            present_params,
            last_present: None,
            blue_noise_view: blue_noise_view.clone(),
            present_pipeline,
            present_build,
            output_tex: None,
            output_view: None,
            output_size: (0, 0),
            present_bind_group: None,
            meter: Meter::new(device),
        }
    }

    fn ensure_output(&mut self, device: &wgpu::Device, size: (u32, u32)) {
        if self.output_size == size && self.present_bind_group.is_some() {
            return;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("low-resolution stylised resolve"),
            size: wgpu::Extent3d {
                width: size.0.max(1),
                height: size.1.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SCENE_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pixel resolve present inputs"),
            layout: &self.present_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.present_params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&self.blue_noise_view),
                },
            ],
        });
        self.output_tex = Some(texture);
        self.output_view = Some(view);
        self.output_size = size;
        self.present_bind_group = Some(bind_group);
    }

    fn target(device: &wgpu::Device, config: &wgpu::SurfaceConfiguration) -> wgpu::TextureView {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("linear HDR scene before tone mapping"),
            size: wgpu::Extent3d {
                width: super::scene_dims(config.width, config.height).0,
                height: super::scene_dims(config.width, config.height).1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SCENE_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        texture.create_view(&Default::default())
    }

    pub fn resize(&mut self, device: &wgpu::Device, config: &wgpu::SurfaceConfiguration) {
        self.inputs = None;
        self.meter.inputs = None;
        self.scene = Self::target(device, config);
        self.size = super::scene_dims(config.width, config.height);
        self.surface_size = (config.width.max(1), config.height.max(1));
        // The low-resolution target is recreated on the next frame at the
        // pixel scale that frame actually uses.
        self.output_tex = None;
        self.output_view = None;
        self.output_size = (0, 0);
        self.present_bind_group = None;
    }

    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        mut settings: [f32; 44],
        timestamps: Option<wgpu::RenderPassTimestampWrites<'_>>,
    ) {
        let debug = settings[3] > 0.5;
        // `render_scale` is the art-pixel size in window pixels (1 = off). The scene
        // may also be smaller than the window; `ratio` is scene / window, so one
        // output texel covers `art * ratio` scene texels (below 1 means upscaling).
        let render_scale = if debug { 1.0 } else { settings[4].max(1.0) };
        let native = render_scale == 1.0 && !self.reference_resolve;
        let ratio = self.size.0 as f32 / self.surface_size.0.max(1) as f32;
        settings[4] = render_scale * ratio;
        // Scene dimensions round independently. Reusing X for Y subtly shifts
        // vertical sampling at odd window sizes and fractional render scales.
        settings[31] = render_scale * self.size.1 as f32 / self.surface_size.1.max(1) as f32;
        if self.last_settings != Some(settings) {
            queue.write_buffer(&self.params, 0, bytemuck::cast_slice(&settings));
            self.last_settings = Some(settings);
        }
        if !native {
            let present = [render_scale, settings[3], 0.0, 0.0];
            if self.last_present != Some(present) {
                queue.write_buffer(&self.present_params, 0, bytemuck::cast_slice(&present));
                self.last_present = Some(present);
            }
            self.ensure_output(device, (
                (self.surface_size.0 as f32 / render_scale).ceil().max(1.0) as u32,
                (self.surface_size.1 as f32 / render_scale).ceil().max(1.0) as u32,
            ));
        }
        let resolved = if native {
            target
        } else if let Some(view) = self.output_view.as_ref() {
            view
        } else {
            return;
        };
        if self.inputs.is_none() {
            self.inputs = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scene antialiasing inputs"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&self.scene),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&self.blue_noise_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: self.meter.gain.as_entire_binding(),
                },
            ],
            }));
        }
        // Meter the lit scene (sky excluded) unless a debug view, the locked
        // review exposure or the lean tier needs the analytic exposure alone.
        let metered = !debug && crate::terrain_review::fixed_exposure().is_none() && !super::lean_shading();
        self.meter.run(device, queue, encoder, &self.scene, depth, &settings, metered);
        let Some(bind_group) = self.inputs.as_ref() else {
            return;
        };
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                multiview_mask: None,
                label: Some("scene antialiasing pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: resolved,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: timestamps.as_ref().map(|t| wgpu::RenderPassTimestampWrites {
                    query_set: t.query_set,
                    beginning_of_pass_write_index: t.beginning_of_pass_write_index,
                    end_of_pass_write_index: if native { t.end_of_pass_write_index } else { None },
                }),
                occlusion_query_set: None,
            });
            let (slot, entry, format, label) = if native {
                (&self.native_pipeline, "fs_native", self.format, "scene resolve native pipeline")
            } else {
                (&self.pipeline, "fs_main", SCENE_FORMAT, "scene resolve scaled pipeline")
            };
            let resolve = slot.get_or_init(|| {
                let (device, (layout, shader)) = (&self.present_build.0, &self.resolve_build);
                let begin = std::time::Instant::now();
                let built = super::pipeline_cache::timed(label, true,
                    || resolve_pipeline(device, layout, shader.get(device), entry, format,
                        super::pipeline_cache::shared_cache()));
                super::pipeline_cache::note_post_resolve_built(begin.elapsed().as_secs_f64() * 1000.0);
                super::pipeline_cache::save_postprocess_after_first_use();
                built
            });
            pass.set_pipeline(resolve);
            pass.set_bind_group(0, bind_group, &[]);
            pass.draw(0..3, 0..1);
        }

        if native { return; }

        let present_pipeline = self.present_pipeline.get_or_init(|| {
            let (device, layout, shader, format) = &self.present_build;
            let begin = std::time::Instant::now();
            let built = super::pipeline_cache::timed(PRESENT_LABEL, true,
                || build_present_pipeline(device, layout, shader.get(device), *format,
                    super::pipeline_cache::shared_cache()));
            super::pipeline_cache::note_present_built(begin.elapsed().as_secs_f64() * 1000.0);
            super::pipeline_cache::save_postprocess_after_first_use();
            built
        });
        let mut present = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            multiview_mask: None,
            label: Some("pixel resolve present pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: timestamps.as_ref().map(|t| wgpu::RenderPassTimestampWrites {
                query_set: t.query_set,
                beginning_of_pass_write_index: None,
                end_of_pass_write_index: t.end_of_pass_write_index,
            }),
            occlusion_query_set: None,
        });
        present.set_pipeline(present_pipeline);
        let Some(present_group) = self.present_bind_group.as_ref() else {
            return;
        };
        present.set_bind_group(0, present_group, &[]);
        present.draw(0..3, 0..1);
    }
}

/// Strength of the sublime landscape grade. `VOXEL_SUBLIME=<0..1>` overrides
/// it for A/B review captures from one executable.
fn sublime_strength() -> f32 {
    static STRENGTH: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *STRENGTH.get_or_init(|| {
        std::env::var("VOXEL_SUBLIME")
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .map_or(1.0, |v| v.clamp(0.0, 2.0))
    })
}

/// Slots 32..44 of the resolve uniform (`sun`, `sublime` and `horizon` in
/// postprocess.wgsl): sun screen UV, sun visibility, reverse-Z depth 64 m
/// ahead, normalised sun tint, grade strength, then the horizon line on
/// screen (UV y at the centre column and its slope), sun elevation and the
/// light-shaft strength (0 on the lean tier). `view_proj` is the
/// reverse-Z rotation-only view projection, so a direction projects directly.
pub(super) fn sublime_params(
    view_proj: glam::Mat4,
    sun_dir: glam::Vec3,
    up: glam::Vec3,
    sun_color: [f32; 3],
    cave_darkness: f32,
    outdoors_view: bool,
    shafts: bool,
) -> [f32; 12] {
    let strength = if outdoors_view {
        sublime_strength() * (1.0 - cave_darkness.clamp(0.0, 1.0))
    } else {
        0.0
    };
    if strength <= 0.0 {
        return [0.0; 12];
    }
    let clip = view_proj * sun_dir.normalize_or_zero().extend(0.0);
    let (uv, in_front) = if clip.w > 1e-4 {
        let ndc = clip.truncate() / clip.w;
        // Far off-axis suns blow up; clamp so the glow falls off smoothly.
        let x = (ndc.x * 0.5 + 0.5).clamp(-4.0, 5.0);
        let y = (0.5 - ndc.y * 0.5).clamp(-4.0, 5.0);
        (glam::Vec2::new(x, y), (clip.w / sun_dir.length().max(1e-4)).clamp(0.0, 1.0))
    } else {
        (glam::Vec2::new(0.5, -4.0), 0.0)
    };
    let elevation = sun_dir.normalize_or_zero().dot(up.normalize_or_zero());
    let above = ((elevation + 0.04) / 0.10).clamp(0.0, 1.0);
    let visibility = above * in_front.sqrt();
    // Depth of a point 64 m straight ahead: z/w of (0, 0, -64) in view space.
    let ahead = view_proj.inverse() * glam::Vec4::new(0.0, 0.0, 0.5, 1.0);
    let forward = (ahead.truncate() / ahead.w).normalize_or_zero();
    let probe = view_proj * (forward * 64.0).extend(1.0);
    let depth_ref = if probe.w > 1e-4 { (probe.z / probe.w).max(1e-9) } else { 1e-6 };
    let peak = sun_color[0].max(sun_color[1]).max(sun_color[2]).max(1e-4);
    let (horizon_y, horizon_slope) = horizon_line(view_proj, forward, up);
    [
        uv.x,
        uv.y,
        visibility,
        depth_ref,
        sun_color[0] / peak,
        sun_color[1] / peak,
        sun_color[2] / peak,
        strength,
        horizon_y,
        horizon_slope,
        elevation,
        if shafts { 1.0 } else { 0.0 },
    ]
}

/// Where the true horizon (the plane square to `up`) crosses the screen: UV y
/// at the centre column and dUV.y/dUV.x, so a rolled camera tilts the line.
/// Looking straight up or down puts the line far off screen.
fn horizon_line(view_proj: glam::Mat4, forward: glam::Vec3, up: glam::Vec3) -> (f32, f32) {
    let up = up.normalize_or_zero();
    let flat = forward - up * forward.dot(up);
    if flat.length_squared() < 1e-6 {
        return (if forward.dot(up) > 0.0 { 5.0 } else { -4.0 }, 0.0);
    }
    let flat = flat.normalize();
    let right = flat.cross(up).normalize_or_zero();
    let project = |d: glam::Vec3| {
        let clip = view_proj * d.extend(0.0);
        (clip.w > 1e-4).then(|| glam::Vec2::new(clip.x / clip.w * 0.5 + 0.5, 0.5 - clip.y / clip.w * 0.5))
    };
    let (Some(a), Some(b)) = (project(flat), project((flat + right * 0.3).normalize())) else {
        return (if forward.dot(up) > 0.0 { 5.0 } else { -4.0 }, 0.0);
    };
    let slope = if (b.x - a.x).abs() > 1e-5 { (b.y - a.y) / (b.x - a.x) } else { 0.0 };
    ((a.y + slope * (0.5 - a.x)).clamp(-4.0, 5.0), slope.clamp(-8.0, 8.0))
}
