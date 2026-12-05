//! What can be seen from where, from the solved planet alone (no voxel columns).
//!
//! The horizon at a place is the highest elevation angle of the ground in each
//! of 16 compass directions, on the curved planet. Openness is its mean: low is
//! a wide view, high is enclosed. A thing is visible from a place when the
//! angle to its top clears the ground between them.
use crate::field::{self, SEA};
use crate::render::display;
use engine_core::cube_sphere::atlas;
use engine_worldgen::{WorldSampleConfig, planetary::review::lab};
use glam::{DVec3, Vec3};

pub const DIRECTIONS: usize = 16;
/// March spacing; the solve's nodes are about 200 m apart.
const STEP_M: f64 = 250.0;
/// Twelve kilometres: past this a 600 m ridge is below the curve for a walker.
const REACH_STEPS: usize = 48;
/// Eye height of someone standing on the ground.
const EYE_M: f64 = 1.7;

/// Ground or sea surface radius at a direction.
fn surface_r(cfg: &WorldSampleConfig, dir: DVec3) -> f64 {
    atlas::RADIUS_M + lab::solved_height(cfg, dir).unwrap_or(f64::from(SEA)).max(f64::from(SEA))
}

/// Elevation angle of a point at radius `r1`, `theta` radians away, seen from radius `r0`.
fn elevation(r0: f64, r1: f64, theta: f64) -> f64 {
    (r1 * theta.cos() - r0).atan2(r1 * theta.sin())
}

/// North and east tangents at a direction; the generator's pole is +Y.
fn tangents(dir: DVec3) -> (DVec3, DVec3) {
    let up = if dir.y.abs() > 0.999 { DVec3::X } else { DVec3::Y };
    let north = (up - dir * dir.dot(up)).normalize();
    (north, north.cross(dir))
}

/// Horizon elevation angles in radians, clockwise from north.
pub fn horizon(cfg: &WorldSampleConfig, dir: DVec3) -> [f32; DIRECTIONS] {
    let r0 = surface_r(cfg, dir) + EYE_M;
    let (north, east) = tangents(dir);
    let mut out = [0.0; DIRECTIONS];
    for (k, slot) in out.iter_mut().enumerate() {
        let a = std::f64::consts::TAU * k as f64 / DIRECTIONS as f64;
        let heading = north * a.cos() + east * a.sin();
        let mut best = f64::NEG_INFINITY;
        for step in 1..=REACH_STEPS {
            let theta = step as f64 * STEP_M / atlas::RADIUS_M;
            let p = dir * theta.cos() + heading * theta.sin();
            best = best.max(elevation(r0, surface_r(cfg, p), theta));
        }
        *slot = best as f32;
    }
    out
}

/// Mean horizon angle in degrees.
pub fn openness_deg(cfg: &WorldSampleConfig, dir: DVec3) -> f32 {
    let h = horizon(cfg, dir);
    (h.iter().sum::<f32>() / DIRECTIONS as f32).to_degrees()
}

/// Whether the top of a thing `height_m` tall standing at `target` is seen from the ground at `dir`.
pub fn sees(cfg: &WorldSampleConfig, dir: DVec3, target: DVec3, height_m: f64) -> bool {
    let r0 = surface_r(cfg, dir) + EYE_M;
    let top = surface_r(cfg, target) + height_m;
    let theta = dir.dot(target).clamp(-1.0, 1.0).acos();
    // Beyond the two geometric horizons nothing can connect, whatever lies between.
    let limit = (atlas::RADIUS_M / r0).min(1.0).acos() + (atlas::RADIUS_M / top).min(1.0).acos();
    if theta > limit { return false; }
    if theta < 1e-9 { return true; }
    let want = elevation(r0, top, theta);
    let heading = (target - dir * dir.dot(target)).normalize();
    let steps = ((theta * atlas::RADIUS_M / STEP_M) as usize).min(2000);
    for step in 1..steps {
        let t = theta * step as f64 / steps as f64;
        let p = dir * t.cos() + heading * t.sin();
        if elevation(r0, surface_r(cfg, p), t) > want { return false; }
    }
    true
}

pub enum Mode { Openness, Viewshed { target: DVec3, height_m: f64 } }

/// Body direction of a longitude and latitude in degrees, pole +Y.
pub fn dir_of(lon_deg: f64, lat_deg: f64) -> DVec3 {
    let (lon, lat) = (lon_deg.to_radians(), lat_deg.to_radians());
    DVec3::new(lat.cos() * lon.cos(), lat.sin(), lat.cos() * lon.sin())
}

/// Orthographic disc of one mode, plus a JSON line of numbers over the land pixels of the disc.
pub fn globe(cfg: &WorldSampleConfig, lon_deg: f64, lat_deg: f64, size: usize, mode: &Mode) -> (Vec<[f32; 3]>, String) {
    let centre = dir_of(lon_deg, lat_deg);
    let east = DVec3::new(-lon_deg.to_radians().sin(), 0.0, lon_deg.to_radians().cos());
    let north = east.cross(centre).normalize();
    let radius = size as f64 * 0.47;
    // (value, is land) per pixel; None off the disc.
    let cells: Vec<Option<(f32, bool)>> = field::par_rows(size, |py| (0..size).map(|px| {
        let (a, b) = ((px as f64 + 0.5 - size as f64 * 0.5) / radius, (size as f64 * 0.5 - py as f64 - 0.5) / radius);
        let c2 = 1.0 - a * a - b * b;
        if c2 <= 0.0 { return None; }
        let dir = (east * a + north * b + centre * c2.sqrt()).normalize();
        let land = lab::solved_height(cfg, dir).is_some_and(|h| h > f64::from(SEA));
        Some((match mode {
            Mode::Openness => openness_deg(cfg, dir),
            Mode::Viewshed { target, height_m } => if sees(cfg, dir, *target, *height_m) { 1.0 } else { 0.0 },
        }, land))
    }).collect());
    let mut land: Vec<f32> = cells.iter().flatten().filter(|c| c.1).map(|c| c.0).collect();
    land.sort_by(f32::total_cmp);
    let at = |q: f32| land.get(((land.len().saturating_sub(1)) as f32 * q) as usize).copied().unwrap_or(0.0);
    let stats = match mode {
        Mode::Openness => format!("{{\"layer\":\"openness\",\"land_pixels\":{},\"min_deg\":{:.2},\"median_deg\":{:.2},\"p90_deg\":{:.2},\"max_deg\":{:.2}}}",
            land.len(), at(0.0), at(0.5), at(0.9), at(1.0)),
        Mode::Viewshed { height_m, .. } => format!("{{\"layer\":\"viewshed\",\"height_m\":{height_m},\"land_pixels\":{},\"land_pixels_seeing\":{},\"share_of_disc_land\":{:.4}}}",
            land.len(), land.iter().filter(|v| **v > 0.5).count(), land.iter().filter(|v| **v > 0.5).count() as f64 / land.len().max(1) as f64),
    };
    let pixels = cells.iter().map(|c| match (c, mode) {
        (None, _) => [0.0; 3],
        (Some((v, land)), Mode::Openness) => {
            // -1 degree (a peak over the curve) to +8 degrees (a deep valley), continuous.
            let t = ((v + 1.0) / 9.0).clamp(0.0, 1.0);
            let c = Vec3::new(0.98, 0.93, 0.62).lerp(Vec3::new(0.10, 0.22, 0.38), t);
            display(if *land { c } else { c * 0.55 }).to_array()
        }
        (Some((v, land)), Mode::Viewshed { .. }) => {
            let base = if *land { Vec3::new(0.30, 0.30, 0.28) } else { Vec3::new(0.08, 0.14, 0.24) };
            display(if *v > 0.5 { base.lerp(Vec3::new(1.0, 0.82, 0.20), 0.8) } else { base }).to_array()
        }
    }).collect();
    (pixels, stats)
}
