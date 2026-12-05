//! Benchmark evidence for streaming order: how many chunks the camera can see
//! have no resident mesh yet.

use glam::{Mat4, Vec3};

use super::ChunkCache;
use super::visibility::{chunk_bounds_sphere, chunk_radial_distance_sq, extract_planes};

/// Render-side view fill timing after a workbench camera move: frames, elapsed ms
/// and meshes uploaded until `missing_in_view` first reaches 0. Never feeds simulation.
#[derive(Clone, Copy, Default)]
struct FillTracker {
    armed: bool,
    start: Option<std::time::Instant>,
    frames: u64,
    chunks: u64,
    ms: f64,
    /// View distance in chunks when the fill was armed; 0 before any arm.
    view_distance_chunks: i32,
    /// In-view chunks without a mesh on the first timed frame, and on the latest.
    missing_start: Option<u64>,
    missing_now: u64,
    /// Elapsed ms and frame when the near ring (8 chunks) first had no missing mesh.
    near_ms: Option<f64>,
    near_frames: u64,
    /// The fill was still incomplete after `FILL_TIMEOUT_MS` and was disarmed.
    timed_out: bool,
    /// Elapsed ms when the first mesh was published after the arm (upload latency).
    first_ms: Option<f64>,
}

/// Upper bound on one timed fill, so a view that never fills stops paying the
/// per-frame `missing_in_view` pass.
const FILL_TIMEOUT_MS: f64 = 60_000.0;

static FILL: std::sync::Mutex<FillTracker> = std::sync::Mutex::new(FillTracker {
    armed: false, start: None, frames: 0, chunks: 0, ms: 0.0,
    view_distance_chunks: 0, missing_start: None, missing_now: 0,
    near_ms: None, near_frames: 0, timed_out: false, first_ms: None,
});

/// Disarm an armed fill that has run past the timeout; ms keeps the elapsed time.
fn expire_fill(fill: &mut FillTracker) {
    if !fill.armed { return; }
    let elapsed = fill.start.map_or(0.0, |s| s.elapsed().as_secs_f64() * 1000.0);
    if elapsed >= FILL_TIMEOUT_MS {
        fill.ms = elapsed;
        fill.armed = false;
        fill.timed_out = true;
        FILL_ARMED.store(false, std::sync::atomic::Ordering::Relaxed);
    }
}

/// `(timed_out, timeout_ms)` for the current or last fill.
pub fn view_fill_timeout() -> (bool, f64) {
    let mut fill = fill_lock();
    expire_fill(&mut fill);
    (fill.timed_out, FILL_TIMEOUT_MS)
}
static FILL_ARMED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn fill_lock() -> std::sync::MutexGuard<'static, FillTracker> {
    FILL.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The fill replaced by the latest arm, kept for before/after comparison.
static PREVIOUS_FILL: std::sync::Mutex<Option<FillTracker>> = std::sync::Mutex::new(None);

/// `(ms, chunks, chunks_per_s, view_distance_chunks, completed)` of the fill
/// before the current one; `None` until a second arm. `completed` is false when
/// it timed out or was re-armed before the view filled.
pub fn view_fill_previous() -> Option<(f64, u64, f64, i32, bool)> {
    let prev = (*PREVIOUS_FILL.lock().unwrap_or_else(std::sync::PoisonError::into_inner))?;
    let rate = if prev.ms > 0.0 { prev.chunks as f64 * 1000.0 / prev.ms } else { 0.0 };
    Some((prev.ms, prev.chunks, rate, prev.view_distance_chunks, !prev.armed && !prev.timed_out))
}

/// `(near_ms, frames, first_upload_ms, timed_out)` of the previous fill; each ms is
/// -1.0 when that point was never reached. `None` until a second arm.
pub fn view_fill_previous_near() -> Option<(f64, u64, f64, bool)> {
    let prev = (*PREVIOUS_FILL.lock().unwrap_or_else(std::sync::PoisonError::into_inner))?;
    Some((prev.near_ms.unwrap_or(-1.0), prev.frames, prev.first_ms.unwrap_or(-1.0), prev.timed_out))
}

/// `(missing_start, near_frames, ms_per_missing_chunk)` of the previous fill, so a
/// before/after pair can be checked for an equal starting deficit. `missing_start`
/// is -1 and the rate -1.0 when no frame was timed. `None` until a second arm.
pub fn view_fill_previous_missing() -> Option<(i64, u64, f64)> {
    let prev = (*PREVIOUS_FILL.lock().unwrap_or_else(std::sync::PoisonError::into_inner))?;
    let start = prev.missing_start.map_or(-1, |m| i64::try_from(m).unwrap_or(i64::MAX));
    let per_chunk = match prev.missing_start {
        Some(m) if m > 0 && prev.ms > 0.0 => prev.ms / m as f64,
        _ => -1.0,
    };
    Some((start, prev.near_frames, per_chunk))
}

/// Start timing a view fill (called by the workbench `camera` op).
pub fn arm_view_fill() {
    let mut fill = fill_lock();
    if fill.start.is_some() {
        let mut prev = *fill;
        if prev.armed { prev.ms = prev.start.map_or(0.0, |s| s.elapsed().as_secs_f64() * 1000.0); }
        *PREVIOUS_FILL.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(prev);
    }
    *fill = FillTracker {
        armed: true,
        start: Some(std::time::Instant::now()),
        view_distance_chunks: crate::render::render_distance_settings().view_distance_chunks,
        ..FillTracker::default()
    };
    FILL_ARMED.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Count meshes published to the GPU while a fill is being timed.
pub fn note_view_fill_uploads(published: u64) {
    if published == 0 || !FILL_ARMED.load(std::sync::atomic::Ordering::Relaxed) { return; }
    let mut fill = fill_lock();
    if fill.armed {
        fill.chunks += published;
        if fill.first_ms.is_none() {
            fill.first_ms = Some(fill.start.map_or(0.0, |s| s.elapsed().as_secs_f64() * 1000.0));
        }
    }
}

/// `(armed, ms, frames, chunks, chunks_per_s)`; ms is elapsed so far while armed.
pub fn view_fill_snapshot() -> (bool, f64, u64, u64, f64) {
    let fill = {
        let mut guard = fill_lock();
        expire_fill(&mut guard);
        *guard
    };
    let ms = if fill.armed { fill.start.map_or(0.0, |s| s.elapsed().as_secs_f64() * 1000.0) } else { fill.ms };
    let rate = if ms > 0.0 { fill.chunks as f64 * 1000.0 / ms } else { 0.0 };
    (fill.armed, ms, fill.frames, fill.chunks, rate)
}

/// `(view_distance_chunks, missing_start, missing_now)`. The distance is the one
/// stated at arm time, or the live setting before any arm; missing_start is -1
/// until a timed frame has run.
pub fn view_fill_detail() -> (i32, i64, u64) {
    let fill = *fill_lock();
    let view = if fill.view_distance_chunks > 0 {
        fill.view_distance_chunks
    } else {
        crate::render::render_distance_settings().view_distance_chunks
    };
    let start = fill.missing_start.map_or(-1, |m| i64::try_from(m).unwrap_or(i64::MAX));
    (view, start, fill.missing_now)
}

/// `(near_ms, near_frames, first_upload_ms)`: time and frames until in-view chunks
/// within 8 chunks all had a mesh, and time to the first published mesh; each ms
/// is -1.0 until that happens for the current arm.
pub fn view_fill_near() -> (f64, u64, f64) {
    let fill = *fill_lock();
    (fill.near_ms.unwrap_or(-1.0), fill.near_frames, fill.first_ms.unwrap_or(-1.0))
}

impl ChunkCache {
    /// Advance the view fill timer once per frame; free unless armed.
    pub fn tick_view_fill(&self, view_proj: Mat4) {
        if !FILL_ARMED.load(std::sync::atomic::Ordering::Relaxed) { return; }
        let (missing, near) = self.missing_in_view(view_proj);
        let mut fill = fill_lock();
        if !fill.armed { return; }
        fill.frames += 1;
        expire_fill(&mut fill);
        if !fill.armed { return; }
        if near == 0 && fill.near_ms.is_none() {
            fill.near_ms = Some(fill.start.map_or(0.0, |s| s.elapsed().as_secs_f64() * 1000.0));
            fill.near_frames = fill.frames;
        }
        let missing_u = missing as u64;
        fill.missing_start.get_or_insert(missing_u);
        fill.missing_now = missing_u;
        if missing == 0 {
            fill.ms = fill.start.map_or(0.0, |s| s.elapsed().as_secs_f64() * 1000.0);
            fill.armed = false;
            FILL_ARMED.store(false, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// Visible chunks inside the frustum (far plane ignored, as in
    /// `build_draw_list`) with no resident GPU mesh: `(all, within 8 chunks)`.
    /// One pass over `visible`; the window calls it only while benchmarking.
    pub fn missing_in_view(&self, view_proj: Mat4) -> (usize, usize) {
        const NEAR_CHUNKS: i32 = 8;
        let planes = extract_planes(view_proj);
        let (mut all, mut near) = (0, 0);
        for key in &self.visible {
            if self.gpu_meshes.contains_key(&key.coord) {
                continue;
            }
            let (center, radius): (Vec3, f32) = chunk_bounds_sphere(key.coord);
            if planes[..5].iter().any(|plane| plane.truncate().dot(center) + plane.w < -radius) {
                continue;
            }
            all += 1;
            if chunk_radial_distance_sq(self.center_chunk, key.coord) <= NEAR_CHUNKS * NEAR_CHUNKS {
                near += 1;
            }
        }
        (all, near)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::streaming::{ChunkGpuMesh, ChunkKey};
    use crate::world::CHUNK_SIZE;
    use glam::IVec3;

    fn key(x: i32, y: i32, z: i32) -> ChunkKey {
        ChunkKey { coord: IVec3::new(x, y, z), lod: 0 }
    }

    #[test]
    fn missing_in_view_counts_frustum_chunks_without_mesh() {
        let mut cache = ChunkCache::new(IVec3::new(-2, 0, -2));
        cache.visible = vec![key(-2, 0, -6), key(-2, 0, 2), key(-2, 0, -40), key(-2, 0, -5)];
        cache.gpu_meshes.insert(IVec3::new(-2, 0, -5), ChunkGpuMesh::test_mesh(6, 0, true, 64));
        // Camera in chunk (-2, 0, -2) looking down -Z: (-2,0,2) is behind it.
        let eye = Vec3::new(-1.5, 0.5, -1.5) * CHUNK_SIZE as f32;
        let view = glam::camera::rh::view::look_at_mat4(eye, eye - Vec3::Z, Vec3::Y);
        let proj = glam::camera::rh::proj::directx::perspective(1.2, 1.0, 0.05, 1.0e6);
        assert_eq!(cache.missing_in_view(proj * view), (2, 1));
    }
}
