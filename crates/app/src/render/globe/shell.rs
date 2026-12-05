//! Cloud shell coverage bake, night-light splats and the volumetric march handoff.

use super::chart::{self, HALF_M, PITCH_M};
use crate::world::{CloudControls, World, WeatherClock, coverage_at};
use engine_core::hash::{hash01, hash_u32};
use glam::{DVec3, IVec2, Vec2};

/// Shell height above `chart::RADIUS_M`; `GLOBE_SHELL_M` in globe_shader.wgsl.
pub const SHELL_HEIGHT_M: f64 = 980.0;
/// Planet altitude band where the march fades out and the shell fades in.
pub const HANDOFF_M: (f64, f64) = (3_200.0, 6_000.0);
/// Fade the local fallback by this height when the shell is still loading.
pub const HANDOFF_FALLBACK_TOP_M: f64 = 10_000.0;
pub const MAX_LIGHTS: usize = 256;
/// Reuse each expensive weather bake while the GPU blends between snapshots.
pub const SHELL_REFRESH_S: f64 = 8.0;
const ANCHORAGE_INTENSITY: f32 = 3.0;
const ANCHORAGE_RADIUS_M: f32 = 1_500.0;
const FACTORY_INTENSITY: f32 = 0.6;
const FACTORY_RADIUS_M: f32 = 400.0;
const NODES_PER_LIGHT: u32 = 64;
const MIN_CLUSTER_NODES: u32 = 8;
/// The march's own cutoff margin above the top slab.
const MARCH_MARGIN_M: f64 = 500.0;

/// Texels per shell face edge: 512, or 256 on the lean tier.
pub fn shell_resolution() -> u32 {
    crate::render::globe_driver::lean_limits(crate::render::lean_shading()).1
}

/// Inputs of one shell face bake.
#[derive(Clone, Copy, Debug)]
pub struct ShellConfig {
    pub resolution: u32,
    pub controls: CloudControls,
    pub weather_seed: u32,
    /// Synced weather day, `synoptic::days`.
    pub days: f64,
}

/// One night light; 32 bytes, `GlobeLight` in globe_shader.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Light {
    pub body: [f32; 3],
    pub radius_m: f32,
    pub intensity: f32,
    pub pad: [f32; 3],
}
const _: [(); 32] = [(); std::mem::size_of::<Light>()];

/// Share of a face edge each shell layer extends past the face on every side
/// (`GLOBE_SHELL_MARGIN` in globe_shell.wgsl). The local weather grain is a
/// flat-strip field, so neighbouring faces disagree at their shared edge; the
/// margin gives the shader real data to cross-fade the two over the overlap.
pub const SHELL_MARGIN: f64 = 0.0625;

/// Chart metres of texel centre `i` on a face edge of `resolution` texels,
/// including the margin past both face edges.
pub(crate) fn texel_chart_m(i: u32, resolution: u32) -> f64 {
    let span = 2.0 * HALF_M * (1.0 + 2.0 * SHELL_MARGIN);
    -HALF_M * (1.0 + 2.0 * SHELL_MARGIN) + (f64::from(i) + 0.5) * span / f64::from(resolution)
}

/// Coverage 0..255 for one face, rows along chart z; chart metres equal world metres.
///
/// Each texel is the clipmap's own sample (`coverage_at`) for the ground point
/// under it, so the shell and the march show one weather state where they hand over.
pub fn bake_shell(cfg: &ShellConfig, time_s: f32, face: u8) -> Vec<u8> {
    let res = cfg.resolution;
    let clock = WeatherClock::new(&cfg.controls, time_s, cfg.days);
    let mut out = Vec::with_capacity((res * res) as usize);
    for j in 0..res {
        for i in 0..res {
            out.push(shell_texel(cfg, clock, face, i, j));
        }
    }
    out
}

/// Coverage 0..255 of texel `(i, j)` on `face`.
pub(crate) fn shell_texel(cfg: &ShellConfig, clock: WeatherClock, face: u8, i: u32, j: u32) -> u8 {
    let x = (f64::from(face) * PITCH_M + texel_chart_m(i, cfg.resolution)) as f32;
    let z = texel_chart_m(j, cfg.resolution) as f32;
    let c = coverage_at(Vec2::new(x, z) + clock.drift_m, clock, cfg.controls, cfg.weather_seed);
    (c * 255.0).round() as u8
}

/// Recovered pressure circulation supplies broad fronts and clearing highs;
/// the existing field retains the local weather grain and preset coverage.
pub(super) fn shell_weather_texel(cfg: &ShellConfig, clock: WeatherClock,
    face: u8, i: u32, j: u32, field: &super::shell_sim::ShellField, hint: &mut usize) -> u8 {
    let x = f64::from(face)*PITCH_M + texel_chart_m(i,cfg.resolution);
    let z = texel_chart_m(j,cfg.resolution);
    // The shared cloud-flow shader warps both the march and orbital lookup;
    // baking the same warp here would apply Karman streets twice in orbit.
    let q = Vec2::new(x as f32,z as f32);
    let local = crate::world::cloud_shell_sample_raw(q + clock.drift_m, clock, cfg.controls, cfg.weather_seed);
    let dir = chart::to_body(DVec3::new(x,0.0,z)).normalize();
    let cover = field.cover_at(dir,hint);
    let c = front_coverage(local, cover, cfg.controls.coverage, clock.planet.is_some());
    (c*255.0).round() as u8
}

/// Coverage 0..1 of the local field inside the pressure solver's fronts; the
/// shell bakes it and, on planets, the march clipmap stores it too.
pub(crate) fn front_coverage(local: f32, cover: f32, preset: f32, planet: bool) -> f32 {
    let enabled = (preset / 0.12).clamp(0.0, 1.0);
    let enabled = enabled * enabled * (3.0 - 2.0 * enabled);
    if planet {
        // Retain moderate-density spiral arms and thin outflow. The steep
        // transfer used for flat-world fronts washed these into clear sky
        // while saturating adjacent eyewalls into one featureless plate.
        let area = ((cover - 0.08 + (preset - 0.5) * 0.33 + (local - 0.5) * 0.06) / 0.74)
            .clamp(0.0, 1.0);
        return (0.22 * area + 0.78 * area * area * (3.0 - 2.0 * area)) * enabled;
    }
    // Keep the surface weather as texture within regional systems. Letting
    // it set the coverage on its own produces thousands of similar specks.
    // Leave optical headroom for fine structure: saturating most of a front
    // at opacity one turned the entire shield into an unbroken white plate.
    // Preserve dense frontal shields, dry slots and clear gaps before adding
    // fine texture. A weak linear cover map made every system translucent.
    // The pressure catalogue owns system placement; don't overlay a second,
    // unrelated set of synthetic cyclone cores from the local weather noise.
    let front = ((cover - 0.12) / 0.66).clamp(0.0, 1.0);
    let organised = front * front * (3.0 - 2.0 * front);
    let regional = 0.30 * organised + 0.07 * cover - 0.055;
    let c = regional + 0.05 * (local - 0.5) + 0.16 * (preset - 0.5);
    let area = ((c - 0.025) / 0.265).clamp(0.0, 1.0);
    // Store occupied area in 0..1 for BOTH renderers. Previously the surface
    // read a 0.58-biased density as coverage, while orbit thresholded it again.
    area * area * (3.0 - 2.0 * area) * enabled
}

/// Blend the solver's larger pressure patterns into the storm catalogue
/// while protecting the clear eye and the densest part of the eyewall.
pub(crate) fn synoptic_cover(density: f32, circulation: f32) -> f32 {
    let headroom = 4.0 * density * (1.0 - density);
    (density + circulation * 0.25 * headroom).clamp(0.0, 1.0)
}

/// Extinction of the authored cloud column, shared by every orbital texel.
/// Coverage controls occupied area; density/thickness and layer amounts set
/// opacity. Setting all layers (or density) to zero cannot leave orbital fog.
pub(super) fn column_opacity(c: &CloudControls) -> f32 {
    let low = c.cumulus + 1.6 * c.stratus + 2.4 * c.cumulonimbus * (0.5 + c.storm_thickness);
    let tau = c.density * (6.0 * c.layer_thickness * low
        + 1.8 * c.altostratus + 0.9 * c.altocumulus + 0.45 * c.cirrus);
    1.0 - (-tau.max(0.0)).exp()
}

/// Top of the highest cloud slab in metres; mirrors `cloud_layer_bounds().high_top`.
pub fn cloud_top_slab_m(controls: &CloudControls) -> f64 {
    let thick = f64::from(controls.layer_thickness.clamp(0.0, 1.0));
    let high = f64::from(controls.layer_separation.clamp(0.0, 1.0));
    let high_base_center = 380.0 + (550.0 - 380.0) * high;
    let high_depth_max = 90.0 + (240.0 - 90.0) * thick;
    high_base_center - 20.0 + high_depth_max + 2.0 + 7_000.0
}

/// Whether the volumetric cloud march runs; above the top slab the shell takes over.
pub fn volumetric_clouds_enabled(altitude_m: f64, top_slab_m: f64) -> bool {
    altitude_m <= top_slab_m + MARCH_MARGIN_M
}

/// Intensity and radius of the anchorage at integer chart cell `site`; hashed so a grid of sites does not read as one.
pub fn site_light(seed: u32, site: IVec2) -> (f32, f32) {
    let key = hash_u32(hash_u32(seed ^ site.x as u32) ^ site.y as u32);
    let intensity = ANCHORAGE_INTENSITY * (0.5 + 0.5 * hash01(key));
    (intensity, ANCHORAGE_RADIUS_M * (0.6 + 0.4 * hash01(key ^ 0x9e37)))
}

/// Caps to `MAX_LIGHTS`: strongest first, then nearest `eye_body`, so equal lights favour the view.
/// Sites carry their chart cell for `site_light`. A chunk with fewer than `MIN_CLUSTER_NODES` nodes
/// gets no light; larger ones get one light of `0.6 * ceil(n / 64)`.
pub fn night_lights_from(seed: u32, sites: &[(DVec3, IVec2)], factory_clusters: &[(DVec3, u32)], eye_body: DVec3) -> Vec<Light> {
    let mut out: Vec<(f64, Light)> = Vec::with_capacity(sites.len() + factory_clusters.len());
    let mut push = |body: DVec3, radius_m, intensity| {
        let b = body.as_vec3();
        if !engine_gpu::spatial::above_spherical_horizon(b.to_array(), radius_m, eye_body.to_array(), chart::RADIUS_M) { return; }
        out.push((body.distance_squared(eye_body), Light { body: [b.x, b.y, b.z], radius_m, intensity, pad: [0.0; 3] }));
    };
    for (body, site) in sites {
        let (intensity, radius_m) = site_light(seed, *site);
        push(*body, radius_m, intensity);
    }
    for (body, nodes) in factory_clusters.iter().filter(|(_, n)| *n >= MIN_CLUSTER_NODES) {
        push(*body, FACTORY_RADIUS_M, FACTORY_INTENSITY * nodes.div_ceil(NODES_PER_LIGHT) as f32);
    }
    out.sort_by(|a, b| b.1.intensity.total_cmp(&a.1.intensity).then(a.0.total_cmp(&b.0)));
    out.truncate(MAX_LIGHTS);
    out.into_iter().map(|(_, light)| light).collect()
}

/// Chart point to body space, or `None` outside the six faces.
fn body_of(world_x: f64, world_z: f64) -> Option<DVec3> {
    let (_, local) = chart::split(DVec3::new(world_x, 0.0, world_z));
    (local.x.abs() <= HALF_M && local.z.abs() <= HALF_M).then(|| chart::to_body(DVec3::new(world_x, 0.0, world_z)))
}

/// Anchorage sites over the whole chart with their chart cells; the shell worker runs this walk.
pub fn anchorage_sites(seed: u32, planet: Option<engine_voxel::WorldSampleConfig>) -> Vec<(DVec3, IVec2)> {
    let cell = f64::from(crate::world::orbital::CELL_M);
    let (x0, x1) = ((-PITCH_M * 0.5 / cell).floor() as i32, ((5.5 * PITCH_M) / cell).ceil() as i32);
    let z_cells = (HALF_M / cell).ceil() as i32;
    let mut sites = Vec::new();
    for cz in -z_cells..=z_cells {
        for cx in x0..=x1 {
            let cell = IVec2::new(cx, cz);
            let site = match planet {
                Some(cfg) => crate::world::orbital::site_for(engine_voxel::WorldSampleConfig { seed, ..cfg }, cell),
                None => crate::world::orbital::site(seed, cell),
            };
            let Some(site) = site else { continue };
            if let Some(body) = body_of(f64::from(site.x), f64::from(site.z)) {
                sites.push((body, IVec2::new(cx, cz)));
            }
        }
    }
    sites
}

/// Factory nodes counted per chunk, at each chunk's body-space centre.
pub fn factory_clusters(world: &World) -> Vec<(DVec3, u32)> {
    let metres = f64::from(world.voxel_scale.meters());
    let mut chunks: std::collections::BTreeMap<[i32; 3], u32> = std::collections::BTreeMap::new();
    for pos in world.factory.nodes.keys() {
        let chunk = [pos.x.div_euclid(32), pos.y.div_euclid(32), pos.z.div_euclid(32)];
        *chunks.entry(chunk).or_default() += 1;
    }
    chunks
        .into_iter()
        .filter_map(|(c, n)| {
            let centre = (glam::IVec3::from(c).as_dvec3() + 0.5) * 32.0 * metres;
            body_of(centre.x, centre.z).map(|b| (b, n))
        })
        .collect()
}

#[cfg(test)]
#[path = "shell_tests.rs"]
mod tests;
