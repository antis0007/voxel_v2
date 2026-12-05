//! Shader composition shared by the renderer and compile-time WGSL validation.
/// Stable diagnostic receipt, not a cryptographic content hash.
pub(crate) fn source_fingerprint(source: &str) -> u64 {
    source.bytes().fold(0xcbf29ce484222325u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    })
}

macro_rules! shader_inputs {
    ($($path:literal),* $(,)?) => { &[$((concat!("src/",$path),include_str!($path))),*] };
}
const SHADER_INPUTS: &[(&str, &str)] = shader_inputs![
    "shaders/portal_composite.wgsl",
    "shaders/gpu_cull.wgsl",
    "shaders/ray_tree.wgsl",
    "shaders/far_voxels.wgsl",
    "shaders/menu_scene.wgsl",
    "shaders/menu_present.wgsl",
    "shaders/loading_globe.wgsl",
    "shaders/ui_magic.wgsl",
    "shaders/ui_prism.wgsl",
    "shaders/camera_lighting_shared.wgsl",
    "shaders/atmosphere_runtime_shared.wgsl",
    "shaders/atmosphere_shared.wgsl",
    "shaders/atmosphere_lut_generation.wgsl",
    "shaders/sky_probe.wgsl",
    "shaders/cloud_shared.wgsl",
    "shaders/cloud_flow_shared.wgsl",
    "shaders/cloud_morphology.wgsl",
    "shaders/weather_volume.wgsl",
    "shaders/underwater_shared.wgsl",
    "shaders/mood_shared.wgsl",
    "shaders/terrain_detail_shared.wgsl",
    "shaders/enchantment_shared.wgsl",
    "shaders/terrain_surface.wgsl",
    "shaders/foliage_coverage.wgsl",
    "shaders/foliage_surface.wgsl",
    "shaders/water_spectrum.wgsl",
    "shaders/fluid_surface_shared.wgsl",
    "shaders/furnishing_surfaces.wgsl",
    "shaders/architectural_surfaces.wgsl",
    "shaders/gilded_surfaces.wgsl",
    "shaders/hell_surfaces.wgsl",
    "shaders/realm_light.wgsl",
    "shaders/crystal_optics.wgsl",
    "shaders/terrain_material_table.wgsl",
    "shaders/world_shader.wgsl",
    "shaders/local_mist_shared.wgsl",
    "shaders/cloud_shader.wgsl",
    "shaders/cloud_composite.wgsl",
    "shaders/sky_shader.wgsl",
    "shaders/celestial_bodies.wgsl",
    "shaders/celestial_sky.wgsl",
    "shaders/planet_air_shared.wgsl",
    "shaders/planet_aurora_shared.wgsl",
    "shaders/cloud_temporal.wgsl",
    "shaders/cloud_weather_sampling.wgsl",
    "shaders/outline_shader.wgsl",
    "shaders/shadow_shader.wgsl",
    "shaders/ui_shader.wgsl",
    "shaders/postprocess.wgsl",
    "shaders/present.wgsl",
    "shaders/color_shared.wgsl",
    "shaders/weather_clip_shared.wgsl",
    "shaders/indirect_shared.wgsl",
    "shaders/indirect_composite.wgsl",
    "shaders/indirect_gather.wgsl",
    "shaders/posed_assets.wgsl",
    "shaders/globe_shader.wgsl",
    "shaders/globe_shell.wgsl",
    "shaders/globe_mask.wgsl",
    "shaders/sky_volume_shared.wgsl",
    "shaders/sky_volume_bake.wgsl",
];

#[allow(dead_code)] // Called only by the build-script crate, never by rendering.
pub(crate) fn shader_input_paths() -> impl Iterator<Item = &'static str> {
    SHADER_INPUTS.iter().map(|p| p.0)
}

/// A cached build-script executable may embed older shader text. Validate fresh
/// files through the SAME composition, without changing runtime file loading.
#[allow(dead_code)]
pub(crate) fn current_validation_source(
    source: String,
    manifest: &std::path::Path,
) -> std::io::Result<String> {
    let mut inputs = SHADER_INPUTS
        .iter()
        .map(|&(path, embedded)| {
            Ok((
                embedded.to_owned(),
                std::fs::read_to_string(manifest.join(path))?,
            ))
        })
        .collect::<std::io::Result<Vec<_>>>()?;
    let current_camera =
        std::fs::read_to_string(manifest.join("src/shaders/camera_lighting_shared.wgsl"))?;
    // Indirect programs use only the camera prefix of the combined declaration.
    inputs.push((
        CAMERA_LIGHTING_WGSL
            .split("struct Lighting")
            .next()
            .unwrap_or_default()
            .to_owned(),
        current_camera
            .split("struct Lighting")
            .next()
            .unwrap_or_default()
            .to_owned(),
    ));
    let mut output = String::with_capacity(source.len());
    let mut cursor = 0;
    while cursor < source.len() {
        let next = inputs
            .iter()
            .filter(|(old, _)| !old.is_empty())
            .filter_map(|(old, new)| {
                source[cursor..]
                    .find(old)
                    .map(|offset| (cursor + offset, old, new))
            })
            .min_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.len().cmp(&a.1.len())));
        let Some((start, old, new)) = next else {
            output.push_str(&source[cursor..]);
            break;
        };
        output.push_str(&source[cursor..start]);
        output.push_str(new);
        cursor = start + old.len();
    }
    Ok(output)
}
/// Terrain frustum cull (render/streaming/gpu_cull.rs).
pub(crate) const GPU_CULL_SHADER: &str = include_str!("shaders/gpu_cull.wgsl");
/// Occupancy-tree ray traversal; the includer declares `ray_tree_words`.
pub(crate) const RAY_TREE_FUNCTIONS: &str = include_str!("shaders/ray_tree.wgsl");
/// Far terrain by ray traversal (render/far_voxels.rs): the frame's camera and
/// lighting declarations, the pass itself, then the tree traversal it calls.
#[allow(dead_code)]
pub(crate) fn far_voxels_shader_source() -> String {
    format!("{CAMERA_LIGHTING_WGSL}\n{}\n{RAY_TREE_FUNCTIONS}", include_str!("shaders/far_voxels.wgsl"))
}
/// Side of the square target the ray tree probe renders, one ray per pixel.
#[allow(dead_code)]
pub(crate) const RAY_TREE_PROBE_SIZE: u32 = 64;

/// One ray per pixel through one tree, for comparing the shader traversal with
/// `engine_voxel::ray_tree::RayTree::raycast`. Output: distance (-1 on a miss)
/// and the hit voxel.
#[allow(dead_code)]
pub(crate) fn ray_tree_probe_shader_source() -> String {
    format!(
        "@group(0) @binding(0) var<storage, read> ray_tree_words: array<u32>;
struct RayTreeProbeRay {{ origin: vec4<f32>, dir: vec4<f32> }}
@group(0) @binding(1) var<storage, read> ray_tree_probe_rays: array<RayTreeProbeRay>;
{RAY_TREE_FUNCTIONS}
@vertex
fn vs_ray_tree_probe(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {{
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}}
@fragment
fn fs_ray_tree_probe(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {{
    let pixel = vec2<u32>(position.xy);
    let ray = ray_tree_probe_rays[pixel.y * {RAY_TREE_PROBE_SIZE}u + pixel.x];
    let hit = ray_tree_cast(0u, ray.origin.xyz, ray.dir.xyz, ray.dir.w);
    if !hit.hit {{ return vec4<f32>(-1.0, 0.0, 0.0, 0.0); }}
    return vec4<f32>(hit.t, vec3<f32>(hit.cell));
}}
"
    )
}
pub(crate) const UI_MAGIC_SHADER: &str = include_str!("shaders/ui_magic.wgsl");
pub(crate) const PORTAL_COMPOSITE_SHADER: &str = include_str!("shaders/portal_composite.wgsl");
pub(crate) const UI_PRISM_SHADER: &str = include_str!("shaders/ui_prism.wgsl");
pub(crate) const MENU_SCENE_SHADER: &str = concat!(
    include_str!("shaders/color_shared.wgsl"),
    "\n",
    include_str!("shaders/menu_scene.wgsl")
);
pub(crate) const MENU_PRESENT_SHADER: &str = include_str!("shaders/menu_present.wgsl");
/// Loading-screen globe; `VOXEL_SHADER_DEV_DIR` swaps the body for A/B captures.
pub(crate) fn loading_globe_shader() -> String {
    [
        std::borrow::Cow::Borrowed(include_str!("shaders/color_shared.wgsl")),
        dev_shader("shaders/loading_globe.wgsl", include_str!("shaders/loading_globe.wgsl")),
    ]
    .join("\n")
}
const CAMERA_LIGHTING_WGSL: &str = include_str!("shaders/camera_lighting_shared.wgsl");
/// `struct Lighting` taken from the combined declaration, for passes that bind
/// the lighting buffer at their own group. Never keep a second copy of the struct:
/// a stale one read `sky_art` 48 bytes early in the cloud composite.
fn lighting_struct_source() -> &'static str {
    let Some(start) = CAMERA_LIGHTING_WGSL.find("struct Lighting") else { return "" };
    let rest = &CAMERA_LIGHTING_WGSL[start..];
    rest.find("};").map_or(rest, |end| &rest[..end + 2])
}
const ATMOSPHERE_RUNTIME_WGSL: &str = include_str!("shaders/atmosphere_runtime_shared.wgsl");
const ATMOSPHERE_WGSL: &str = include_str!("shaders/atmosphere_shared.wgsl");
pub(crate) const ATMOSPHERE_LUT_GENERATION_WGSL: &str =
    include_str!("shaders/atmosphere_lut_generation.wgsl");
/// Runtime LUT generation source; `VOXEL_SHADER_DEV_DIR` swaps it like the
/// other atmosphere shaders, so a transport change needs a relaunch, not a rebuild.
pub(crate) fn atmosphere_lut_generation_source() -> String {
    dev_shader("shaders/atmosphere_lut_generation.wgsl", ATMOSPHERE_LUT_GENERATION_WGSL).into_owned()
}
const CLOUD_SHARED_WGSL: &str = include_str!("shaders/cloud_shared.wgsl");
const CLOUD_MORPHOLOGY_WGSL: &str = concat!(
    include_str!("shaders/cloud_flow_shared.wgsl"),
    "\n",
    include_str!("shaders/cloud_morphology.wgsl")
);
const WEATHER_VOLUME_WGSL: &str = include_str!("shaders/weather_volume.wgsl");
const UNDERWATER_WGSL: &str = include_str!("shaders/underwater_shared.wgsl");
const MOOD_WGSL: &str = include_str!("shaders/mood_shared.wgsl");

const LOCAL_MIST_WGSL: &str = include_str!("shaders/local_mist_shared.wgsl");
const CLOUD_SHADER_BODY: &str = include_str!("shaders/cloud_shader.wgsl");
const CLOUD_COMPOSITE_SHADER_BODY: &str = include_str!("shaders/cloud_composite.wgsl");
/// Development only: with `VOXEL_SHADER_DEV_DIR=<repo>/crates/app/src` the
/// world (terrain) and orbital shaders (globe tiles, cloud shell, planet air,
/// celestial sky) load from disk at startup, so a look change needs a relaunch and no rebuild.
/// An unset variable or a missing file uses the validated built-in source.
fn dev_shader(path: &str, built_in: &'static str) -> std::borrow::Cow<'static, str> {
    DEV_READ_PATHS.with(|paths| {
        if let Some(paths) = paths.borrow_mut().as_mut() {
            paths.push(path.to_owned());
        }
    });
    let Some(dir) = std::env::var_os("VOXEL_SHADER_DEV_DIR") else {
        return std::borrow::Cow::Borrowed(built_in);
    };
    match std::fs::read_to_string(std::path::Path::new(&dir).join(path)) {
        Ok(text) => {
            eprintln!("[shader-dev] {path} loaded from disk");
            std::borrow::Cow::Owned(text)
        }
        Err(error) => {
            eprintln!("[shader-dev] {path}: {error}; using the built-in source");
            DEV_READ_ERRORS.with(|errors| errors.borrow_mut().push(format!("{path}: {error}")));
            std::borrow::Cow::Borrowed(built_in)
        }
    }
}

thread_local! {
    /// Read failures from `dev_shader`, collected by `reload_dev` only.
    static DEV_READ_ERRORS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Paths `dev_shader` was asked for; recording only while `dev_check_unchecked` runs.
    static DEV_READ_PATHS: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
}

/// Shader inputs that `shader_check` does NOT re-read from the dev dir (composed
/// from built-in constants), so a typo there is not caught. Needs no dev dir.
pub(crate) fn dev_check_unchecked() -> Vec<&'static str> {
    DEV_READ_PATHS.with(|paths| *paths.borrow_mut() = Some(Vec::new()));
    DEV_READ_ERRORS.with(|errors| errors.borrow_mut().clear());
    let _ = dev_check_sources();
    DEV_READ_ERRORS.with(|errors| errors.borrow_mut().clear());
    let read = DEV_READ_PATHS.with(|paths| paths.borrow_mut().take()).unwrap_or_default();
    shader_input_paths()
        .map(|path| path.strip_prefix("src/").unwrap_or(path))
        .filter(|path| !read.iter().any(|r| r == path))
        .collect()
}

/// Development only: re-reads the terrain, props and fluids group from
/// `VOXEL_SHADER_DEV_DIR` for an in-session reload. Refused when the variable is
/// unset; any unreadable file is an error rather than a silent built-in fallback.
pub(crate) fn reload_dev(hardware_filtering: bool) -> Result<String, String> {
    if std::env::var_os("VOXEL_SHADER_DEV_DIR").is_none() {
        return Err("Shader reload needs VOXEL_SHADER_DEV_DIR set to <repo>/crates/app/src".into());
    }
    DEV_READ_ERRORS.with(|errors| errors.borrow_mut().clear());
    let source = world_shader_source_for_filtering(hardware_filtering);
    let errors = DEV_READ_ERRORS.with(|errors| std::mem::take(&mut *errors.borrow_mut()));
    if errors.is_empty() { Ok(source) } else { Err(errors.join("; ")) }
}

/// Development only: the scene resolve (post) source re-read from
/// `VOXEL_SHADER_DEV_DIR`, composed like `POSTPROCESS_SHADER`. Refused when unset.
pub(crate) fn reload_dev_post() -> Result<String, String> {
    if std::env::var_os("VOXEL_SHADER_DEV_DIR").is_none() {
        return Err("Shader reload needs VOXEL_SHADER_DEV_DIR set to <repo>/crates/app/src".into());
    }
    DEV_READ_ERRORS.with(|errors| errors.borrow_mut().clear());
    let source = [
        dev_shader("shaders/color_shared.wgsl", include_str!("shaders/color_shared.wgsl")),
        dev_shader("shaders/postprocess.wgsl", include_str!("shaders/postprocess.wgsl")),
    ].join("\n");
    let errors = DEV_READ_ERRORS.with(|errors| std::mem::take(&mut *errors.borrow_mut()));
    if errors.is_empty() { Ok(source) } else { Err(errors.join("; ")) }
}

/// Development only: the sky source re-read from `VOXEL_SHADER_DEV_DIR`,
/// composed by `sky_shader_source_for_filtering`. Refused when unset.
pub(crate) fn reload_dev_sky(hardware_filtering: bool) -> Result<String, String> {
    if std::env::var_os("VOXEL_SHADER_DEV_DIR").is_none() {
        return Err("Shader reload needs VOXEL_SHADER_DEV_DIR set to <repo>/crates/app/src".into());
    }
    DEV_READ_ERRORS.with(|errors| errors.borrow_mut().clear());
    let source = sky_shader_source_for_filtering(hardware_filtering);
    let errors = DEV_READ_ERRORS.with(|errors| std::mem::take(&mut *errors.borrow_mut()));
    if errors.is_empty() { Ok(source) } else { Err(errors.join("; ")) }
}

/// Development only: the UI overlay source re-read from `VOXEL_SHADER_DEV_DIR`
/// (single file, same as `UI_SHADER`). Refused when unset.
pub(crate) fn reload_dev_ui() -> Result<String, String> {
    if std::env::var_os("VOXEL_SHADER_DEV_DIR").is_none() {
        return Err("Shader reload needs VOXEL_SHADER_DEV_DIR set to <repo>/crates/app/src".into());
    }
    DEV_READ_ERRORS.with(|errors| errors.borrow_mut().clear());
    let source = dev_shader("shaders/ui_shader.wgsl", UI_SHADER).into_owned();
    let errors = DEV_READ_ERRORS.with(|errors| std::mem::take(&mut *errors.borrow_mut()));
    if errors.is_empty() { Ok(source) } else { Err(errors.join("; ")) }
}

/// Development only: the outline/line source re-read from `VOXEL_SHADER_DEV_DIR`
/// (single file, same as `LINE_SHADER`). Refused when unset.
pub(crate) fn reload_dev_line() -> Result<String, String> {
    if std::env::var_os("VOXEL_SHADER_DEV_DIR").is_none() {
        return Err("Shader reload needs VOXEL_SHADER_DEV_DIR set to <repo>/crates/app/src".into());
    }
    DEV_READ_ERRORS.with(|errors| errors.borrow_mut().clear());
    let source = dev_shader("shaders/outline_shader.wgsl", LINE_SHADER).into_owned();
    let errors = DEV_READ_ERRORS.with(|errors| std::mem::take(&mut *errors.borrow_mut()));
    if errors.is_empty() { Ok(source) } else { Err(errors.join("; ")) }
}

/// Development only: the entity posing compute source re-read from `VOXEL_SHADER_DEV_DIR`
/// (single file, same as `posed_assets_shader_source`). Refused when unset.
pub(crate) fn reload_dev_posed() -> Result<String, String> {
    if std::env::var_os("VOXEL_SHADER_DEV_DIR").is_none() {
        return Err("Shader reload needs VOXEL_SHADER_DEV_DIR set to <repo>/crates/app/src".into());
    }
    DEV_READ_ERRORS.with(|errors| errors.borrow_mut().clear());
    let source = dev_shader("shaders/posed_assets.wgsl", POSED_ASSETS_BODY).into_owned();
    let errors = DEV_READ_ERRORS.with(|errors| std::mem::take(&mut *errors.borrow_mut()));
    if errors.is_empty() { Ok(source) } else { Err(errors.join("; ")) }
}

/// Development only: the shadow source re-read from `VOXEL_SHADER_DEV_DIR`, composed
/// like `SHADOW_SHADER`. Validated by the reload op; swapped live only with `include_shadow`.
pub(crate) fn reload_dev_shadow() -> Result<String, String> {
    if std::env::var_os("VOXEL_SHADER_DEV_DIR").is_none() {
        return Err("Shader reload needs VOXEL_SHADER_DEV_DIR set to <repo>/crates/app/src".into());
    }
    DEV_READ_ERRORS.with(|errors| errors.borrow_mut().clear());
    let source = [
        dev_shader("shaders/terrain_detail_shared.wgsl", include_str!("shaders/terrain_detail_shared.wgsl")),
        dev_shader("shaders/foliage_coverage.wgsl", include_str!("shaders/foliage_coverage.wgsl")),
        dev_shader("shaders/shadow_shader.wgsl", include_str!("shaders/shadow_shader.wgsl")),
    ].join("\n");
    let errors = DEV_READ_ERRORS.with(|errors| std::mem::take(&mut *errors.borrow_mut()));
    if errors.is_empty() { Ok(source) } else { Err(errors.join("; ")) }
}

/// Development only: the terrain cull/compaction compute source re-read from the
/// shader dev dir (single file, same as `GPU_CULL_SHADER`). Only reached from the
/// reload path, which `request_shader_reload` already gates on the dev dir.
pub(crate) fn reload_dev_cull() -> Result<String, String> {
    DEV_READ_ERRORS.with(|errors| errors.borrow_mut().clear());
    let source = dev_shader("shaders/gpu_cull.wgsl", GPU_CULL_SHADER).into_owned();
    let errors = DEV_READ_ERRORS.with(|errors| std::mem::take(&mut *errors.borrow_mut()));
    if errors.is_empty() { Ok(source) } else { Err(errors.join("; ")) }
}

/// Development only: recomposes the checked modules from `VOXEL_SHADER_DEV_DIR`
/// for the read-only `shader_check` op. Returns (dir, modules, read errors);
/// refused when the variable is unset. Running pipelines are never touched.
/// `dev_dir` comes from the caller's startup switch table (dev_switches); no env read here.
pub(crate) fn dev_check_modules(dev_dir: Option<&str>) -> Result<(String, Vec<(&'static str, String)>, Vec<String>), String> {
    let Some(dir) = dev_dir else {
        return Err("unsupported: shader_check needs VOXEL_SHADER_DEV_DIR set to <repo>/crates/app/src".into());
    };
    DEV_READ_ERRORS.with(|errors| errors.borrow_mut().clear());
    let sources = dev_check_sources();
    let modules = DEV_CHECK_NAMES.iter().copied().zip(sources).collect();
    let errors = DEV_READ_ERRORS.with(|errors| std::mem::take(&mut *errors.borrow_mut()));
    Ok((dir.to_owned(), modules, errors))
}

/// The `shader_check` compositions, in `DEV_CHECK_NAMES` order.
fn dev_check_sources() -> [String; 32] {
    [
        // Constants elsewhere; re-read here so a dev-dir typo in these files is seen too.
        dev_shader("shaders/gpu_cull.wgsl", GPU_CULL_SHADER).into_owned(),
        globe_shader_source(),
        // Pass 4: far voxels re-read with its ray tree traversal (runtime uses built-ins).
        // Pass 6: shared camera, runtime-atmosphere and cloud headers re-read in these
        // check-only compositions (runtime pipelines keep the built-ins).
        format!("{}\n{}\n{}",
            dev_shader("shaders/camera_lighting_shared.wgsl", CAMERA_LIGHTING_WGSL),
            dev_shader("shaders/far_voxels.wgsl", include_str!("shaders/far_voxels.wgsl")),
            dev_shader("shaders/ray_tree.wgsl", RAY_TREE_FUNCTIONS)),
        world_shader_source(),
        sky_shader_source(),
        cloud_shader_source(),
        cloud_composite_shader_source(),
        // Pass 5: temporal body re-read here (the runtime keeps the built-in).
        format!("{}\n{}\n{}\n{}\n{}",
            dev_shader("shaders/camera_lighting_shared.wgsl", CAMERA_LIGHTING_WGSL),
            dev_shader("shaders/atmosphere_runtime_shared.wgsl", ATMOSPHERE_RUNTIME_WGSL),
            dev_shader("shaders/atmosphere_shared.wgsl", ATMOSPHERE_WGSL),
            dev_shader("shaders/cloud_shared.wgsl", CLOUD_SHARED_WGSL),
            dev_shader("shaders/cloud_temporal.wgsl", CLOUD_TEMPORAL_SHADER_BODY)),
        [
            dev_shader("shaders/color_shared.wgsl", include_str!("shaders/color_shared.wgsl")),
            dev_shader("shaders/postprocess.wgsl", include_str!("shaders/postprocess.wgsl")),
        ].join("\n"),
        loading_globe_shader(),
        // Pass 2: per-frame sky probe and posed assets, then the hardware-filtering
        // variants that devices with filterable float textures actually run.
        format!("{}\n{}\n{}\n{}",
            dev_shader("shaders/camera_lighting_shared.wgsl", CAMERA_LIGHTING_WGSL),
            dev_shader("shaders/atmosphere_runtime_shared.wgsl", ATMOSPHERE_RUNTIME_WGSL),
            dev_shader("shaders/atmosphere_shared.wgsl", ATMOSPHERE_WGSL),
            dev_shader("shaders/sky_probe.wgsl", SKY_PROBE_BODY)),
        dev_shader("shaders/posed_assets.wgsl", POSED_ASSETS_BODY).into_owned(),
        globe_shader_source_for_filtering(true),
        world_shader_source_for_filtering(true),
        sky_shader_source_for_filtering(true),
        cloud_shader_source_for_filtering(true),
        // Pass 3: single-file and colour-prefixed passes the runtime loads as
        // constants (UI, menu, outline, shadow, present, bake) plus indirect light.
        dev_shader("shaders/ui_shader.wgsl", UI_SHADER).into_owned(),
        dev_shader("shaders/ui_magic.wgsl", UI_MAGIC_SHADER).into_owned(),
        dev_shader("shaders/ui_prism.wgsl", UI_PRISM_SHADER).into_owned(),
        dev_shader("shaders/portal_composite.wgsl", PORTAL_COMPOSITE_SHADER).into_owned(),
        dev_shader("shaders/outline_shader.wgsl", LINE_SHADER).into_owned(),
        dev_shader("shaders/sky_volume_bake.wgsl", SKY_VOLUME_BAKE_SHADER).into_owned(),
        dev_shader("shaders/menu_present.wgsl", MENU_PRESENT_SHADER).into_owned(),
        [
            dev_shader("shaders/color_shared.wgsl", include_str!("shaders/color_shared.wgsl")),
            dev_shader("shaders/menu_scene.wgsl", include_str!("shaders/menu_scene.wgsl")),
        ].join("\n"),
        [
            dev_shader("shaders/color_shared.wgsl", include_str!("shaders/color_shared.wgsl")),
            dev_shader("shaders/present.wgsl", include_str!("shaders/present.wgsl")),
        ].join("\n"),
        [
            dev_shader("shaders/terrain_detail_shared.wgsl", include_str!("shaders/terrain_detail_shared.wgsl")),
            dev_shader("shaders/foliage_coverage.wgsl", include_str!("shaders/foliage_coverage.wgsl")),
            dev_shader("shaders/shadow_shader.wgsl", include_str!("shaders/shadow_shader.wgsl")),
        ].join("\n"),
        indirect_shader_source(false),
        indirect_shader_source(true),
        dev_shader("shaders/atmosphere_lut_generation.wgsl", ATMOSPHERE_LUT_GENERATION_WGSL).into_owned(),
        // Pass 7: the cloud chain with every shared header re-read (flow, morphology,
        // weather volume/clip/sampling); the runtime cloud pipeline keeps the built-ins.
        format!("{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
            dev_shader("shaders/camera_lighting_shared.wgsl", CAMERA_LIGHTING_WGSL),
            dev_shader("shaders/atmosphere_runtime_shared.wgsl", ATMOSPHERE_RUNTIME_WGSL),
            dev_shader("shaders/atmosphere_shared.wgsl", ATMOSPHERE_WGSL),
            dev_shader("shaders/cloud_shared.wgsl", CLOUD_SHARED_WGSL),
            dev_shader("shaders/cloud_flow_shared.wgsl", include_str!("shaders/cloud_flow_shared.wgsl")),
            dev_shader("shaders/cloud_morphology.wgsl", include_str!("shaders/cloud_morphology.wgsl")),
            dev_shader("shaders/weather_volume.wgsl", WEATHER_VOLUME_WGSL),
            dev_shader("shaders/weather_clip_shared.wgsl", WEATHER_CLIP_WGSL),
            dev_shader("shaders/cloud_weather_sampling.wgsl", CLOUD_WEATHER_SAMPLING_WGSL),
            dev_shader("shaders/cloud_shader.wgsl", CLOUD_SHADER_BODY)),
        // Pass 7: the sky composition with the local mist header re-read.
        format!("{}\n{}\n{}\n{}\n{}\n{}\n{}",
            dev_shader("shaders/camera_lighting_shared.wgsl", CAMERA_LIGHTING_WGSL),
            dev_shader("shaders/atmosphere_runtime_shared.wgsl", ATMOSPHERE_RUNTIME_WGSL),
            dev_shader("shaders/atmosphere_shared.wgsl", ATMOSPHERE_WGSL),
            dev_shader("shaders/local_mist_shared.wgsl", LOCAL_MIST_WGSL),
            dev_shader("shaders/underwater_shared.wgsl", UNDERWATER_WGSL),
            dev_shader("shaders/mood_shared.wgsl", MOOD_WGSL),
            sky_shader_body()),
        // Pass 8: indirect gather with the shared indirect header and camera re-read
        // (the runtime indirect programs keep the built-ins).
        format!("{}\n{}\n{}\n{}",
            dev_shader("shaders/camera_lighting_shared.wgsl", CAMERA_LIGHTING_WGSL).replace(
                "@group(1) @binding(0) var<uniform> light : Lighting;",
                "@group(1) @binding(5) var<uniform> light : Lighting;"),
            dev_shader("shaders/indirect_shared.wgsl", include_str!("shaders/indirect_shared.wgsl")),
            dev_shader("shaders/crystal_optics.wgsl", include_str!("shaders/crystal_optics.wgsl")),
            dev_shader("shaders/indirect_gather.wgsl", include_str!("shaders/indirect_gather.wgsl"))),
    ]
}

/// Module names `dev_check_modules` composes, in order; reported even without a dev dir.
pub(crate) const DEV_CHECK_NAMES: [&str; 32] = [
    "gpu_cull", "globe", "far_voxels", "world", "sky", "cloud", "cloud_composite", "cloud_temporal",
    "postprocess", "loading_globe", "sky_probe", "posed_assets",
    "globe_hw", "world_hw", "sky_hw", "cloud_hw",
    "ui", "ui_magic", "ui_prism", "portal_composite", "outline", "sky_volume_bake", "menu_present",
    "menu_scene", "present", "shadow", "indirect_gather", "indirect_composite",
    "atmosphere_lut", "cloud_dev", "sky_dev", "indirect_dev",
];

/// Development only: newest modification time of `shaders/*.wgsl` under
/// `VOXEL_SHADER_DEV_DIR`, polled by the opt-in `VOXEL_SHADER_DEV_WATCH` reload.
pub(crate) fn dev_dir_stamp() -> Option<std::time::SystemTime> {
    let dir = std::env::var_os("VOXEL_SHADER_DEV_DIR")?;
    let entries = std::fs::read_dir(std::path::Path::new(&dir).join("shaders")).ok()?;
    entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "wgsl"))
        .filter_map(|entry| entry.metadata().ok()?.modified().ok())
        .max()
}

macro_rules! dev_shaders {
    ($($path:literal),* $(,)?) => {
        [$(dev_shader($path, include_str!($path))),*].join("\n")
    };
}

/// Terrain, props and fluids. `VOXEL_SHADER_DEV_DIR` swaps any of these files
/// from disk, so ground-lighting A/B variants need a relaunch, not a rebuild.
fn world_shader_body() -> String {
    dev_shaders![
        "shaders/terrain_detail_shared.wgsl",
        "shaders/enchantment_shared.wgsl",
        "shaders/terrain_surface.wgsl",
        "shaders/foliage_coverage.wgsl",
        "shaders/foliage_surface.wgsl",
        "shaders/water_spectrum.wgsl",
        "shaders/fluid_surface_shared.wgsl",
        "shaders/furnishing_surfaces.wgsl",
        "shaders/architectural_surfaces.wgsl",
        "shaders/gilded_surfaces.wgsl",
        "shaders/hell_surfaces.wgsl",
        "shaders/realm_light.wgsl",
        "shaders/sky_volume_shared.wgsl",
        "shaders/crystal_optics.wgsl",
        "shaders/terrain_material_table.wgsl",
    "shaders/world_shader.wgsl",
    ]
}

fn sky_shader_body() -> String {
    dev_shaders![
        "shaders/planet_aurora_shared.wgsl",
        "shaders/planet_air_shared.wgsl",
        "shaders/celestial_bodies.wgsl",
        "shaders/celestial_sky.wgsl",
        "shaders/sky_shader.wgsl",
    ]
}
const SKY_PROBE_BODY: &str = include_str!("shaders/sky_probe.wgsl");
const POSED_ASSETS_BODY: &str = include_str!("shaders/posed_assets.wgsl");
fn globe_shader_body() -> String {
    dev_shaders![
        "shaders/planet_aurora_shared.wgsl",
        "shaders/planet_air_shared.wgsl",
        "shaders/water_spectrum.wgsl",
        "shaders/globe_shader.wgsl",
        "shaders/cloud_flow_shared.wgsl",
        "shaders/globe_shell.wgsl",
        "shaders/globe_mask.wgsl",
    ]
}

/// Globe tiles (`render/globe/gpu.rs`); binds only its own group, so it composes only the planet air model.
pub(crate) fn globe_shader_source() -> String {
    globe_shader_source_for_filtering(false)
}

pub(crate) fn globe_shader_source_for_filtering(hardware_filtering: bool) -> String {
    planet_air_sampling(
        globe_shader_body(),
        "shell_sampler",
        hardware_filtering,
    )
}

fn planet_air_sampling(source: String, sampler: &str, hardware_filtering: bool) -> String {
    if !hardware_filtering {
        return source;
    }
    let fallback = "return cel_depth_sample(uv);";
    assert_eq!(
        source.matches(fallback).count(),
        1,
        "planet depth sampling marker changed"
    );
    source.replace(fallback, &format!(
        "let dims = vec2<f32>(textureDimensions(planet_depth_texture));\n    return textureSampleLevel(planet_depth_texture, {sampler}, (uv * (dims - vec2<f32>(1.0)) + vec2<f32>(0.5)) / dims, 0.0).rg;"))
}

/// Poses resident rigid scene assets (`render/posed_assets.rs`).
pub(crate) fn posed_assets_shader_source() -> String {
    POSED_ASSETS_BODY.to_owned()
}
const CLOUD_TEMPORAL_SHADER_BODY: &str = include_str!("shaders/cloud_temporal.wgsl");
const CLOUD_WEATHER_SAMPLING_WGSL: &str = include_str!("shaders/cloud_weather_sampling.wgsl");
const WEATHER_CLIP_WGSL: &str = include_str!("shaders/weather_clip_shared.wgsl");

pub(crate) fn world_shader_source() -> String {
    world_shader_source_for_filtering(false)
}

pub(crate) fn world_shader_source_for_filtering(hardware_filtering: bool) -> String {
    format!(
        "{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        CAMERA_LIGHTING_WGSL,
        ATMOSPHERE_RUNTIME_WGSL,
        dev_shader("shaders/atmosphere_shared.wgsl", ATMOSPHERE_WGSL),
        CLOUD_SHARED_WGSL,
        LOCAL_MIST_WGSL,
        dev_shader("shaders/underwater_shared.wgsl", UNDERWATER_WGSL),
        dev_shader("shaders/mood_shared.wgsl", MOOD_WGSL),
        WEATHER_CLIP_WGSL,
        weather_sampling_source(hardware_filtering),
        world_shader_body()
    )
}

/// Per-frame sky and sun terms shared by every terrain pixel (`SkyProbe`).
pub(crate) fn sky_probe_shader_source() -> String {
    format!(
        "{}
{}
{}
{}",
        CAMERA_LIGHTING_WGSL, ATMOSPHERE_RUNTIME_WGSL,
        dev_shader("shaders/atmosphere_shared.wgsl", ATMOSPHERE_WGSL), SKY_PROBE_BODY
    )
}

pub(crate) fn sky_shader_source() -> String {
    sky_shader_source_for_filtering(false)
}

pub(crate) fn sky_shader_source_for_filtering(hardware_filtering: bool) -> String {
    planet_air_sampling(
        format!(
            "{}\n{}\n{}\n{}\n{}\n{}\n{}",
            CAMERA_LIGHTING_WGSL,
            ATMOSPHERE_RUNTIME_WGSL,
            dev_shader("shaders/atmosphere_shared.wgsl", ATMOSPHERE_WGSL),
            LOCAL_MIST_WGSL,
            dev_shader("shaders/underwater_shared.wgsl", UNDERWATER_WGSL),
            dev_shader("shaders/mood_shared.wgsl", MOOD_WGSL),
            sky_shader_body()
        ),
        "atmosphere_sampler",
        hardware_filtering,
    )
}

// Build-time validation entry (build.rs). The runtime calls the filtering variant.
#[allow(dead_code)]
pub(crate) fn cloud_shader_source() -> String {
    cloud_shader_source_for_filtering(false)
}

/// Keep float32 precision and identical bilinear sampling. Hardware filtering
/// replaces four loads + address arithmetic where the adapter supports it.
/// Unsupported devices retain the explicit four-tap implementation.
pub(crate) fn weather_sampling_source(hardware_filtering: bool) -> &'static str {
    if hardware_filtering {
        r#"fn sample_weather_bilinear(tex: texture_2d_array<f32>, uv: vec2<f32>, level: i32) -> vec4<f32> {
            let dims = vec2<f32>(textureDimensions(tex));
            let clamped = clamp(uv, vec2<f32>(0.5)/dims, vec2<f32>(1.0)-vec2<f32>(0.5)/dims);
            return textureSampleLevel(tex, cloud_field_sampler, clamped, level, 0.0);
        }"#
    } else {
        CLOUD_WEATHER_SAMPLING_WGSL
    }
}

pub(crate) fn cloud_shader_source_for_filtering(hardware_filtering: bool) -> String {
    format!(
        "{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        CAMERA_LIGHTING_WGSL,
        ATMOSPHERE_RUNTIME_WGSL,
        dev_shader("shaders/atmosphere_shared.wgsl", ATMOSPHERE_WGSL),
        CLOUD_SHARED_WGSL,
        CLOUD_MORPHOLOGY_WGSL,
        WEATHER_VOLUME_WGSL,
        WEATHER_CLIP_WGSL,
        weather_sampling_source(hardware_filtering),
        dev_shader("shaders/cloud_shader.wgsl", CLOUD_SHADER_BODY)
    )
}

pub(crate) fn cloud_composite_shader_source() -> String {
    // Reuse the camera declaration in the existing texture group, keeping the
    // composite within four bind groups. Depth classification needs the exact
    // projection coefficients at every world scale.
    let camera = CAMERA_LIGHTING_WGSL
        .split("struct Lighting")
        .next()
        .unwrap_or_default()
        .replace("@group(0) @binding(0)", "@group(1) @binding(2)");
    format!(
        "{}\n{}\n{}\n{}\n{}\n{}\n{}",
        camera,
        lighting_struct_source(),
        ATMOSPHERE_RUNTIME_WGSL,
        WEATHER_CLIP_WGSL,
        CLOUD_WEATHER_SAMPLING_WGSL,
        CLOUD_SHARED_WGSL,
        dev_shader("shaders/cloud_composite.wgsl", CLOUD_COMPOSITE_SHADER_BODY)
    )
}

pub(crate) fn cloud_temporal_shader_source() -> String {
    format!(
        "{}\n{}\n{}\n{}\n{}",
        CAMERA_LIGHTING_WGSL,
        ATMOSPHERE_RUNTIME_WGSL,
        dev_shader("shaders/atmosphere_shared.wgsl", ATMOSPHERE_WGSL),
        CLOUD_SHARED_WGSL,
        CLOUD_TEMPORAL_SHADER_BODY
    )
}

pub(crate) const LINE_SHADER: &str = include_str!("shaders/outline_shader.wgsl");
pub(crate) const SHADOW_SHADER: &str = concat!(
    include_str!("shaders/terrain_detail_shared.wgsl"),
    "\n",
    include_str!("shaders/foliage_coverage.wgsl"),
    "\n",
    include_str!("shaders/shadow_shader.wgsl")
);
pub(crate) const UI_SHADER: &str = include_str!("shaders/ui_shader.wgsl");
pub(crate) const SKY_VOLUME_BAKE_SHADER: &str = include_str!("shaders/sky_volume_bake.wgsl");
pub(crate) const POSTPROCESS_SHADER: &str = concat!(
    include_str!("shaders/color_shared.wgsl"),
    "\n",
    include_str!("shaders/postprocess.wgsl")
);
pub(crate) const EXPOSURE_METER_SHADER: &str = include_str!("shaders/exposure_meter.wgsl");
pub(crate) const PRESENT_SHADER: &str = concat!(
    include_str!("shaders/color_shared.wgsl"),
    "\n",
    include_str!("shaders/present.wgsl")
);
// Kept on purpose (docs/design/EXPEDITION_DEPTH_DESIGN.md):
// validated by build.rs, not yet dispatched by the runtime.

pub(crate) fn indirect_shader_source(composite: bool) -> String {
    // Same lighting layout, relocated beside the screen inputs.
    let camera = CAMERA_LIGHTING_WGSL.replace(
        "@group(1) @binding(0) var<uniform> light : Lighting;",
        "@group(1) @binding(5) var<uniform> light : Lighting;");
    format!("{}\n{}\n{}\n{}", camera,
        include_str!("shaders/indirect_shared.wgsl"),
        if composite { std::borrow::Cow::Borrowed("") } else { dev_shader("shaders/crystal_optics.wgsl", include_str!("shaders/crystal_optics.wgsl")) },
        if composite { dev_shader("shaders/indirect_composite.wgsl", include_str!("shaders/indirect_composite.wgsl")) }
        else { dev_shader("shaders/indirect_gather.wgsl", include_str!("shaders/indirect_gather.wgsl")) })
}

/// WGSL spelling and std140-style alignment of a host field type.
pub(crate) trait WgslType {
    const WGSL: &'static str;
    const ALIGN: usize;
}
macro_rules! wgsl_impl {
    ($($t:ty => $n:expr, $a:expr;)*) => {$(
        impl WgslType for $t { const WGSL: &'static str = $n; const ALIGN: usize = $a; }
    )*};
}
wgsl_impl! {
    f32 => "f32", 4;
    u32 => "u32", 4;
    i32 => "i32", 4;
    [f32; 2] => "vec2<f32>", 8;
    [f32; 4] => "vec4<f32>", 16;
    [i32; 4] => "vec4<i32>", 16;
    [[f32; 4]; 4] => "mat4x4<f32>", 16;
    [u32; 4] => "vec4<u32>", 16;
    [[f32; 4]; 5] => "array<vec4<f32>, 5>", 16;
}

/// Declares a repr(C) uniform once: emits the struct, its WGSL text, and
/// compile-time alignment asserts on every field offset.
macro_rules! host_struct {
    ($(#[$m:meta])* $v:vis struct $name:ident {
        $( $(#[$fm:meta])* $fv:vis $f:ident : $t:ty ),* $(,)?
    }) => {
        $(#[$m])*
        #[repr(C)]
        #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
        $v struct $name { $( $(#[$fm])* $fv $f: $t, )* }
        $( const _: () = assert!(
            std::mem::offset_of!($name, $f) % <$t as $crate::shader_sources::WgslType>::ALIGN == 0,
            "field offset breaks WGSL alignment"
        ); )*
        impl $name {
            #[allow(dead_code)]
            pub(crate) fn wgsl_decl() -> String {
                let mut s = format!("struct {} {{\n", stringify!($name));
                $( s.push_str(&format!("    {}: {},\n", stringify!($f),
                    <$t as $crate::shader_sources::WgslType>::WGSL)); )*
                s.push_str("};\n");
                s
            }
        }
    };
}
pub(crate) use host_struct;

#[cfg(test)]
mod validation_receipt {
    #[test]
    fn embedded_world_matches_the_build_validator_source() {
        assert_eq!(
            format!(
                "{:016x}",
                super::source_fingerprint(&super::world_shader_source())
            ),
            env!("VOXEL_VALIDATED_WORLD_FNV"),
            "copied source timestamps reused a stale shader validation result"
        );
    }
}

#[cfg(test)]
#[path = "world_shader_files.rs"]
mod world_shader_files;

#[cfg(test)]
mod world_file_list {
    /// The art_refiner tool reads this list from disk; it must match the embedded program.
    #[test]
    fn refiner_file_list_matches_the_world_program() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/shaders");
        let disk: Vec<String> = super::world_shader_files::WORLD_SHADER_FILES
            .iter()
            .map(|f| std::fs::read_to_string(dir.join(f)).expect("world shader file"))
            .collect();
        assert_eq!(
            disk.join("\n").replace("\r\n", "\n"),
            super::world_shader_source().replace("\r\n", "\n")
        );
    }
}
