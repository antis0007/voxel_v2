//! Motion-compensated playback between two retained history frames.
//!
//! Frames are fixed-grid snapshots a few Myr apart. Dissolving one into the
//! next makes coasts flip a coarse texel at a time while plates stand still.
//! Instead every display point follows its plate's recorded Euler rotation
//! back into the older frame and forward into the newer one, so crust slides
//! continuously and only newly formed or consumed crust fades.
//!
//! The globe shader does the carrying per pixel (`globe_carry`): the host only
//! uploads both frames' plate ownership, seam tints and each plate's rotation,
//! once per frame interval. Playback between frames costs no CPU and has no
//! steps. The shader draws each frame's plate seams at screen resolution from
//! that ownership (`globe_seam_line`), carried with the crust, and hands the
//! older frame's seams over to the newer frame's across the interval, so a seam
//! is continuous through every frame swap.
use std::sync::{Arc, Mutex};

use engine_worldgen::planetary::DriftFrame;
use glam::{Quat, Vec3};

/// Plates the shader's rotation table holds; snapshots carry at most 40.
pub const MAX_PLATES: usize = 64;

/// Both frames' plate per texel, interleaved (newer, older), each plate's
/// scaled-axis rotation (radians) from the older frame to the newer one, and
/// the seam tint of the newer frame's six faces followed by the older frame's.
pub struct Motion {
    pub key: u64,
    pub n: usize,
    pub plates: Vec<[u16; 2]>,
    pub axes: Vec<[f32; 3]>,
    /// Per plate, the rotation (quaternion xyzw) from the first frame to the
    /// older one, so the shader can pin texture detail to the crust itself.
    pub origin: Vec<[f32; 4]>,
    /// Margin colour (linear rgb) and seam strength (a) on both sides of
    /// every plate boundary, zero elsewhere; 12 faces.
    pub tint: Vec<[u8; 4]>,
}

static CACHE: Mutex<Option<Arc<Motion>>> = Mutex::new(None);

/// Motion into `to`, or `None` when it records none (older generators) or the
/// frames do not share a grid, leaving the caller's crossfade in place.
pub(in super::super) fn of(world: u64, frames: &[Arc<DriftFrame>], from: &DriftFrame, to: &DriftFrame,
    colours: &[[f32; 3]; 3])
    -> Option<Arc<Motion>>
{
    let n = to.n;
    if to.motion.is_empty() || to.motion.len() > MAX_PLATES || from.myr >= to.myr || n < 2
        || from.n != n || from.texels.len() != 6 * n * n || to.texels.len() != 6 * n * n
    {
        return None;
    }
    // Match the surface grid: carry on the fine relief when both frames have
    // it (the shader carries only when ownership and albedo share a grid).
    let fine = match (&from.fine, &to.fine) {
        (Some(a), Some(b)) if !super::coarse() && a.n == b.n && a.plate.len() == 6 * a.n * a.n && b.plate.len() == a.plate.len() => Some((a, b)),
        _ => None,
    };
    let key = world.rotate_left(29) ^ 0x2d1b_5a0e_7c39_c000 ^ u64::from(to.myr);
    let mut slot = CACHE.lock().ok()?;
    if let Some(m) = slot.as_ref() && m.key == key {
        return Some(Arc::clone(m));
    }
    let probe_t = std::time::Instant::now(); // PROBE
    let (grid, now, before): (usize, Vec<u16>, Vec<u16>) = match fine {
        Some((a, b)) => (b.n, b.plate.iter().map(|&p| u16::from(p)).collect(), a.plate.iter().map(|&p| u16::from(p)).collect()),
        None => (n, to.texels.iter().map(|t| t.plate).collect(), from.texels.iter().map(|t| t.plate).collect()),
    };
    let mut tints = tint(grid, &now, to, colours);
    tints.extend(tint(grid, &before, from, colours));
    let plates = now.iter().zip(&before).map(|(&a, &b)| [a, b]).collect();
    let m = Arc::new(Motion { key, n: grid, plates, axes: to.motion.clone(), origin: origin(frames, from), tint: tints });
    eprintln!("[geology-probe] motion n={} {:.2} ms", n, probe_t.elapsed().as_secs_f64() * 1e3); // PROBE
    *slot = Some(Arc::clone(&m));
    Some(m)
}

/// Each plate's rotation from the first frame to `from`, composed over every
/// published interval. Detail sampled in that frame rides with the crust and
/// is continuous through frame swaps; a sphere-fixed pattern would make
/// coasts and seams swing back and forth once per interval.
fn origin(frames: &[Arc<DriftFrame>], from: &DriftFrame) -> Vec<[f32; 4]> {
    let mut q = vec![Quat::IDENTITY; MAX_PLATES];
    for f in frames.iter().take_while(|f| f.myr <= from.myr) {
        for (p, a) in f.motion.iter().take(MAX_PLATES).enumerate() {
            q[p] = (Quat::from_scaled_axis(Vec3::from_array(*a)) * q[p]).normalize();
        }
    }
    q.iter().map(|q| q.to_array()).collect()
}

/// Two-sided seam tint: each texel touching another plate carries its margin
/// colour, so the field is full strength along the boundary contour wherever
/// the shader's line lands on it.
fn tint(n: usize, plates: &[u16], frame: &DriftFrame, colours: &[[f32; 3]; 3]) -> Vec<[u8; 4]> {
    let unit = |v: f32| (255.0 * v.clamp(0.0, 1.0)).round() as u8;
    (0..plates.len())
        .map(|i| {
            let (x, z) = (i % n, i / n % n);
            let own = plates[i];
            let differs = |j: usize| plates[j] != own;
            let edge = (x > 0 && differs(i - 1)) || (x + 1 < n && differs(i + 1))
                || (z > 0 && differs(i - n)) || (z + 1 < n && differs(i + n));
            if !edge {
                return [0; 4];
            }
            let stress = frame.texels[super::coarse_of(i, n, frame.n)].stress;
            let (rgb, strength) = super::margin_tint(stress, colours);
            [unit(rgb[0]), unit(rgb[1]), unit(rgb[2]), unit(strength)]
        })
        .collect()
}
