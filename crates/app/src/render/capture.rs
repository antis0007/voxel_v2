//! Opt-in renderer captures for visual review independent of desktop focus.
use std::{
    path::PathBuf,
    sync::{mpsc, OnceLock},
    time::{Duration, Instant},
};

#[path = "capture_video.rs"]
mod video;
pub(super) const MAX_PENDING_READBACKS: usize = 2;

struct EncodeJob {
    path: PathBuf,
    rgba: Vec<u8>,
    width: u32,
    height: u32,
}

enum WriterMessage {
    Frame(EncodeJob),
    Flush(mpsc::Sender<bool>, Instant),
}

// Two waiting RGBA frames (~7 MiB at 720p), plus the one being encoded.
// Video retains one previous real frame; key PNGs use one temporary copy.
// Slow storage never creates an unbounded queue or blocks the render thread.
static WRITER: OnceLock<Option<mpsc::SyncSender<WriterMessage>>> = OnceLock::new();

fn enqueue(job: EncodeJob) {
    let writer = WRITER.get_or_init(|| {
        let (sender, receiver) = mpsc::sync_channel(2);
        match std::thread::Builder::new()
            .name("capture-writer".into())
            .spawn(move || {
                let mut video = video::VideoWriter::from_env();
                while let Ok(message) = receiver.recv() {
                    match message {
                        WriterMessage::Frame(job) => {
                            if video::bench_index(&job.path).is_some() {
                                if let Some(video) = &mut video {
                                    video.frame(job);
                                } else {
                                    write_png(job);
                                }
                            } else {
                                write_png(job);
                            }
                        }
                        WriterMessage::Flush(done, deadline) => {
                            let success = video.as_mut().is_none_or(|v| v.finish(deadline));
                            let _ = done.send(success);
                        }
                    }
                }
            }) {
            Ok(_) => Some(sender),
            Err(error) => {
                eprintln!("[capture] cannot start PNG writer: {error}");
                None
            }
        }
    });
    let Some(writer) = writer else {
        eprintln!(
            "[capture] dropped {}: PNG writer unavailable",
            job.path.display()
        );
        cancel_live_frame(&job.path);
        return;
    };
    match writer.try_send(WriterMessage::Frame(job)) {
        Ok(()) => {}
        Err(mpsc::TrySendError::Full(WriterMessage::Frame(job))) => {
            eprintln!(
                "[capture] dropped {}: PNG queue full (capacity=2)",
                job.path.display()
            );
            cancel_live_frame(&job.path);
        }
        Err(mpsc::TrySendError::Disconnected(WriterMessage::Frame(job))) => {
            eprintln!(
                "[capture] dropped {}: PNG writer disconnected",
                job.path.display()
            );
            cancel_live_frame(&job.path);
        }
        _ => unreachable!("enqueue sends frames only"),
    }
}

pub(crate) const LIVE_FRAME_NAME: &str = "_live.png";

#[derive(Clone, Copy, Debug)]
pub(crate) struct LiveFrameSnapshot {
    pub seq: u64,
    pub width: u32,
    pub height: u32,
}

struct LiveFrameState {
    seq: u64,
    width: u32,
    height: u32,
    pending: bool,
    max_width: u32,
}

static LIVE_FRAME: std::sync::Mutex<LiveFrameState> = std::sync::Mutex::new(LiveFrameState {
    seq: 0,
    width: 0,
    height: 0,
    pending: false,
    max_width: 640,
});

fn lock_live_frame() -> std::sync::MutexGuard<'static, LiveFrameState> {
    LIVE_FRAME.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn is_live_frame(path: &std::path::Path) -> bool {
    path.file_name().and_then(|n| n.to_str()) == Some(LIVE_FRAME_NAME)
}

pub(crate) fn begin_live_frame(max_width: u32) -> (LiveFrameSnapshot, bool) {
    let mut state = lock_live_frame();
    let snap = LiveFrameSnapshot { seq: state.seq, width: state.width, height: state.height };
    if state.pending {
        return (snap, false);
    }
    state.pending = true;
    state.max_width = max_width;
    (snap, true)
}

pub(crate) fn cancel_live_frame(path: &std::path::Path) {
    if is_live_frame(path) {
        lock_live_frame().pending = false;
    }
}

fn complete_live_frame(path: &std::path::Path, dims: Option<(u32, u32)>) {
    if !is_live_frame(path) {
        return;
    }
    let mut state = lock_live_frame();
    state.pending = false;
    if let Some((width, height)) = dims {
        state.seq = state.seq.saturating_add(1);
        state.width = width;
        state.height = height;
    }
}

fn downscale_rgba(rgba: Vec<u8>, src_w: u32, src_h: u32, max_width: u32) -> (Vec<u8>, u32, u32) {
    if src_w <= max_width || src_w == 0 || src_h == 0 || max_width == 0 {
        return (rgba, src_w, src_h);
    }
    let dst_w = max_width;
    let dst_h = ((u64::from(src_h) * u64::from(dst_w)) / u64::from(src_w)).max(1) as u32;
    let stride = src_w as usize * 4;
    let mut out = Vec::with_capacity(dst_w as usize * dst_h as usize * 4);
    for dy in 0..dst_h {
        let sy0 = ((u64::from(dy) * u64::from(src_h)) / u64::from(dst_h)) as usize;
        let sy1 = (((u64::from(dy) + 1) * u64::from(src_h)) / u64::from(dst_h))
            .max(sy0 as u64 + 1)
            .min(u64::from(src_h)) as usize;
        for dx in 0..dst_w {
            let sx0 = ((u64::from(dx) * u64::from(src_w)) / u64::from(dst_w)) as usize;
            let sx1 = (((u64::from(dx) + 1) * u64::from(src_w)) / u64::from(dst_w))
                .max(sx0 as u64 + 1)
                .min(u64::from(src_w)) as usize;
            let (mut r, mut g, mut b, mut count) = (0u64, 0u64, 0u64, 0u64);
            for sy in sy0..sy1 {
                let row = sy * stride;
                for sx in sx0..sx1 {
                    let idx = row + sx * 4;
                    if let Some(px) = rgba.get(idx..idx + 3) {
                        r += u64::from(px[0]);
                        g += u64::from(px[1]);
                        b += u64::from(px[2]);
                        count += 1;
                    }
                }
            }
            let denom = count.max(1);
            out.push((r / denom) as u8);
            out.push((g / denom) as u8);
            out.push((b / denom) as u8);
            out.push(255);
        }
    }
    (out, dst_w, dst_h)
}

// One opt-in acceptance capture is observed at a time. The writer acknowledges
// only after PNG encoding and the filesystem write have succeeded; requesting
// a capture or draining the writer alone does not prove GPU readback completed.
static WATCHED: std::sync::Mutex<Option<(PathBuf, Option<bool>)>> = std::sync::Mutex::new(None);
fn lock_watched() -> std::sync::MutexGuard<'static, Option<(PathBuf, Option<bool>)>> {
    WATCHED.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
pub(crate) fn watch(path: PathBuf) { *lock_watched() = Some((path, None)); }
pub(crate) fn watched_result(path: &std::path::Path) -> Option<bool> {
    lock_watched().as_ref().filter(|(p, _)| p == path).and_then(|(_, result)| *result)
}
fn acknowledge(path: &std::path::Path, success: bool) {
    if let Some((p, result)) = lock_watched().as_mut() && p == path {
        *result = Some(success);
    }
}

/// Read-only review numbers from a captured RGBA buffer; pixels are never written.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CaptureMetrics {
    /// Median 8-bit luma of the darkest quarter of pixels (overcast shadow check).
    pub dark_quartile_median_luma: u8,
    /// Overall median 8-bit luma.
    pub median_luma: u8,
    /// Dark-quartile median over overall median; higher means greyer, lifted shadows.
    pub grey_lift_ratio: f32,
    /// Fraction of interior pixels whose luma stands out from all four neighbours
    /// by more than `SPECKLE_DELTA` in the same direction (isolated edge speckle).
    pub edge_speckle_rate: f32,
    pub pixels: u64,
}

const SPECKLE_DELTA: i32 = 32;

fn luma(px: &[u8]) -> u8 {
    match px {
        [r, g, b, ..] => ((54 * u32::from(*r) + 183 * u32::from(*g) + 19 * u32::from(*b)) >> 8) as u8,
        _ => 0,
    }
}

/// Bounded single pass plus a 256-bin histogram; None when the buffer does not match the size.
pub(crate) fn analyze_rgba(rgba: &[u8], width: u32, height: u32) -> Option<CaptureMetrics> {
    let (w, h) = (width as usize, height as usize);
    let count = w.checked_mul(h)?;
    if count == 0 || rgba.len() < count.checked_mul(4)? {
        return None;
    }
    let lumas: Vec<u8> = rgba.chunks_exact(4).take(count).map(luma).collect();
    let mut histogram = [0u64; 256];
    for &l in &lumas {
        histogram[l as usize] += 1;
    }
    let nth = |rank: u64| -> u8 {
        let mut seen = 0u64;
        for (value, &n) in histogram.iter().enumerate() {
            seen += n;
            if seen > rank {
                return value as u8;
            }
        }
        255
    };
    let total = count as u64;
    let median_luma = nth(total / 2);
    // Median of the darkest quarter is the 12.5th percentile.
    let dark_quartile_median_luma = nth(total / 8);
    let grey_lift_ratio = if median_luma == 0 {
        0.0
    } else {
        f32::from(dark_quartile_median_luma) / f32::from(median_luma)
    };
    let (mut speckles, mut interior) = (0u64, 0u64);
    if w >= 3 && h >= 3 {
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let at = |xx: usize, yy: usize| i32::from(lumas.get(yy * w + xx).copied().unwrap_or(0));
                let c = at(x, y);
                let n = [at(x - 1, y), at(x + 1, y), at(x, y - 1), at(x, y + 1)];
                interior += 1;
                if n.iter().all(|&v| c - v > SPECKLE_DELTA) || n.iter().all(|&v| v - c > SPECKLE_DELTA) {
                    speckles += 1;
                }
            }
        }
    }
    let edge_speckle_rate = if interior == 0 { 0.0 } else { speckles as f32 / interior as f32 };
    Some(CaptureMetrics { dark_quartile_median_luma, median_luma, grey_lift_ratio, edge_speckle_rate, pixels: total })
}

/// Analyse a fixed 8x8 in-memory pattern (two dark rows of luma 32, mid grey 128, one white
/// pixel at (3,3)) so the analyser can be checked without a window or a saved file.
/// Expected: median 128, dark-quartile median 32, grey lift 0.25, speckle 1/36.
/// `variant` picks a known "after" pattern for a before/after check: `lifted` raises the dark
/// rows to 64 (grey lift 0.5, as greyed overcast shadows would), `speckled` adds three more
/// isolated white pixels (speckle 4/36, as a noisy ice edge would), `tinted` makes the dark
/// rows blue at about the same luma (stats shadow saturation high), `edge_speckled` puts two
/// white pixels on the dark/mid edge (stats rect speckles on that band). Unknown variants are None.
pub(crate) fn analyze_reference_pattern(variant: Option<&str>) -> Option<CaptureMetrics> {
    let (rgba, w, h) = reference_rgba(variant)?;
    analyze_rgba(&rgba, w, h)
}

fn reference_rgba(variant: Option<&str>) -> Option<(Vec<u8>, u32, u32)> {
    // `tinted` keeps the dark rows near luma 32 but blue-tinted (a coloured shadow, so the
    // stats shadow saturation reads well above the grey 0 of the other patterns).
    let (dark, whites): ([u8; 3], &[(usize, usize)]) = match variant {
        None => ([32; 3], &[(3, 3)]),
        Some("lifted") => ([64; 3], &[(3, 3)]),
        Some("speckled") => ([32; 3], &[(3, 3), (5, 3), (3, 5), (5, 5)]),
        Some("tinted") => ([20, 32, 56], &[(3, 3)]),
        // Ice-edge speckle: two isolated white pixels on the mid row next to the dark rows, so a
        // stats rect over the dark/mid edge band ([0,1,8,2]) counts 2 where the base pattern counts 0.
        Some("edge_speckled") => ([32; 3], &[(3, 3), (2, 2), (5, 2)]),
        // Ice border pair for the stats ice-edge metric: a grey-216 ice block at x 2..=5, y 4..=6.
        // `iced` keeps a clean border (10 border pixels, energy about 0.0164); `ice_speckled`
        // turns two border pixels white (same 10 pixels, energy about 0.0230).
        Some("iced") => ([32; 3], &[]),
        Some("ice_speckled") => ([32; 3], &[(3, 4), (4, 6)]),
        Some(_) => return None,
    };
    let ice_block = matches!(variant, Some("iced" | "ice_speckled"));
    let (w, h) = (8usize, 8usize);
    let mut rgba = vec![0u8; w * h * 4];
    for (i, px) in rgba.chunks_exact_mut(4).enumerate() {
        let (x, y) = (i % w, i / w);
        let [r, g, b] = if y < 2 { dark } else if whites.contains(&(x, y)) { [255; 3] }
            else if ice_block && (2..=5).contains(&x) && (4..=6).contains(&y) { [216; 3] } else { [128; 3] };
        px.copy_from_slice(&[r, g, b, 255]);
    }
    Some((rgba, w as u32, h as u32))
}

/// Shadow tint and median-speckle numbers for one capture (read-only, deterministic).
#[derive(Clone, Copy, Debug)]
pub(crate) struct CaptureStats {
    /// Pixels below the 25th luma percentile (all pixels at it when none are below).
    pub shadow_pixels: u64,
    /// Mean linear RGB of those shadow pixels.
    pub shadow_mean_linear_rgb: [f32; 3],
    /// Mean HSV-style saturation of the shadow pixels; grey-lit shadows sit near 0.
    pub shadow_saturation: f32,
    /// Interior pixels whose luma differs from their 3x3 median by more than 0.25.
    pub speckles: u64,
    pub speckle_per_megapixel: f32,
    /// Same count limited to the optional `[x, y, width, height]` rect (clamped).
    pub rect_speckles: Option<u64>,
    pub rect_speckle_per_megapixel: Option<f32>,
    pub pixels: u64,
    /// 5th and 10th luma percentiles (deep overcast shadow level).
    pub shadow_p5_luma: u8,
    pub shadow_p10_luma: u8,
    /// Mean saturation of pixels at or below the 10th percentile; 0 is a neutral grey shadow.
    pub p10_shadow_saturation: f32,
    /// Interior pixels whose 3x3 luma range is at least `EDGE_RANGE` (bright-to-dark edges).
    pub edge_pixels: u64,
    /// Edge pixels whose 3x3 Laplacian exceeds six times the local range (ice-edge speckle proxy;
    /// a clean step edge stays at or below five times).
    pub edge_laplacian_outliers: u64,
    pub edge_outlier_fraction: f32,
    /// Overcast fraction staged by the atmosphere when the stats were taken (0 without a renderer).
    pub cloud_cover: f32,
    /// `p10_shadow_saturation * cloud_cover`: shadow tint that remains under overcast light,
    /// where shadows should read as neutral grey; 0 under clear sky or with grey shadows.
    pub overcast_shadow_tint: f32,
    /// Mean linear relative luminance (Rec. 709 weights) of the shadow pixels.
    pub shadow_mean_luminance: f32,
    /// Variance of the shadow pixels' linear chroma (max - min channel); 0 when the tint is uniform.
    pub shadow_chroma_variance: f32,
    /// Interior ice-like pixels (luma >= `ICE_LUMA`, blue >= red) with a non-ice 4-neighbour.
    pub ice_edge_pixels: u64,
    /// Mean squared normalised 4-neighbour Laplacian over those ice-border pixels
    /// (high-frequency edge energy; a soft ice border reads low, a speckled one high).
    pub ice_edge_gradient_energy: f32,
    /// Same three lighting metrics restricted to the stats rect (shadow threshold stays the
    /// whole-frame 25th percentile so both frames compare one fixed region). None without a rect.
    pub rect_shadow_mean_luminance: Option<f32>,
    pub rect_shadow_chroma_variance: Option<f32>,
    pub rect_ice_edge_pixels: Option<u64>,
    pub rect_ice_edge_gradient_energy: Option<f32>,
    /// 50th luma percentile (denominator of the shadow-floor ratio).
    pub p50_luma: u8,
    /// `p10_luma / max(p50_luma, 1e-4) * cloud_cover`: how far overcast lifts the shadow floor.
    pub overcast_shadow_floor_ratio: f32,
    /// Interior pixels with luma >= `ICE_LUMA` and at least one 3x3 neighbour below it.
    pub bright_boundary_pixels: u64,
    /// Fraction of those whose 3x3 luma Laplacian `|8c - neighbours| / 8` exceeds
    /// `ICE_SPECKLE_LAPLACIAN` (a clean block corner stays below; an isolated bright pixel exceeds it).
    pub ice_edge_speckle_density: f32,
}

/// Shadow luminance, shadow chroma variance, ice-border pixel count and energy inside
/// `[x0, x1) x [y0, y1)`; mirrors the whole-frame loops in `capture_stats_rgba`.
fn region_lighting(pixels: &[&[u8]], lumas: &[u8], w: usize, h: usize, is_shadow: &dyn Fn(u8) -> bool,
    (x0, y0, x1, y1): (usize, usize, usize, usize)) -> (f32, f32, u64, f32) {
    let (mut n, mut lum_sum, mut chroma_sum, mut chroma_sq) = (0u64, 0f64, 0f64, 0f64);
    let is_ice = |i: usize| pixels.get(i).is_some_and(|p| lumas.get(i).is_some_and(|&l| l >= ICE_LUMA) && p[2] >= p[0]);
    let at = |j: usize| f64::from(lumas.get(j).copied().unwrap_or(0));
    let (mut ice_n, mut ice_energy) = (0u64, 0f64);
    for y in y0..y1.min(h) {
        for x in x0..x1.min(w) {
            let i = y * w + x;
            let (Some(px), Some(&l)) = (pixels.get(i), lumas.get(i)) else { continue };
            if is_shadow(l) {
                let lin = [srgb_to_linear(px[0]), srgb_to_linear(px[1]), srgb_to_linear(px[2])];
                let (mx, mn) = (lin[0].max(lin[1]).max(lin[2]), lin[0].min(lin[1]).min(lin[2]));
                lum_sum += f64::from(0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]);
                chroma_sum += f64::from(mx - mn);
                chroma_sq += f64::from(mx - mn) * f64::from(mx - mn);
                n += 1;
            }
            if x == 0 || y == 0 || x + 1 >= w || y + 1 >= h {
                continue;
            }
            let around = [i - 1, i + 1, i - w, i + w];
            if !is_ice(i) || around.iter().all(|&j| is_ice(j)) {
                continue;
            }
            let lap = (4.0 * at(i) - around.iter().map(|&j| at(j)).sum::<f64>()) / (4.0 * 255.0);
            ice_energy += lap * lap;
            ice_n += 1;
        }
    }
    let d = n.max(1) as f64;
    let variance = (chroma_sq / d - (chroma_sum / d) * (chroma_sum / d)).max(0.0);
    ((lum_sum / d) as f32, variance as f32, ice_n, (ice_energy / ice_n.max(1) as f64) as f32)
}

const ICE_LUMA: u8 = 160;
const STATS_SPECKLE_THRESHOLD: f32 = 0.25;
const EDGE_RANGE: i32 = 64;
const ICE_SPECKLE_LAPLACIAN: i32 = 64;

/// `--capture-ice-overcast-metrics` launch flag, read once; off by default. Gates only the
/// read-only `capture_overcast_ice_metrics` engine op.
pub(crate) fn ice_overcast_metrics_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--capture-ice-overcast-metrics"))
}

/// `p10 / max(p50, 1e-4) * cover`, with cover clamped to 0..=1.
fn shadow_floor_ratio(p10: u8, p50: u8, cover: f32) -> f32 {
    f32::from(p10) / f32::from(p50).max(1.0e-4) * cover.clamp(0.0, 1.0)
}

fn shadow_ice_metrics_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|a| a == "--capture-shadow-ice-metrics"))
}

fn srgb_to_linear(v: u8) -> f32 {
    let c = f32::from(v) / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// Pure statistics over an RGBA buffer; None when the buffer does not match the size.
pub(crate) fn capture_stats_rgba(rgba: &[u8], width: u32, height: u32, rect: Option<[u32; 4]>) -> Option<CaptureStats> {
    let (w, h) = (width as usize, height as usize);
    let count = w.checked_mul(h)?;
    if count == 0 || rgba.len() < count.checked_mul(4)? {
        return None;
    }
    let pixels: Vec<&[u8]> = rgba.chunks_exact(4).take(count).collect();
    let lumas: Vec<u8> = pixels.iter().map(|p| luma(p)).collect();
    let mut histogram = [0u64; 256];
    for &l in &lumas {
        histogram[l as usize] += 1;
    }
    let percentile = |rank: u64| -> u8 {
        let mut seen = 0u64;
        for (value, &n) in histogram.iter().enumerate() {
            seen += n;
            if seen > rank {
                return value as u8;
            }
        }
        255
    };
    let p25 = percentile(count as u64 / 4);
    let (shadow_p5_luma, shadow_p10_luma) = (percentile(count as u64 * 5 / 100), percentile(count as u64 / 10));
    let p50_luma = percentile(count as u64 / 2);
    let (mut p10_sat, mut p10_n) = (0f64, 0u64);
    for (px, &l) in pixels.iter().zip(&lumas) {
        if l <= shadow_p10_luma {
            let lin = [srgb_to_linear(px[0]), srgb_to_linear(px[1]), srgb_to_linear(px[2])];
            let (mx, mn) = (lin[0].max(lin[1]).max(lin[2]), lin[0].min(lin[1]).min(lin[2]));
            p10_sat += if mx > 0.0 { f64::from((mx - mn) / mx) } else { 0.0 };
            p10_n += 1;
        }
    }
    let p10_shadow_saturation = (p10_sat / p10_n.max(1) as f64) as f32;
    let cloud_cover = super::atmosphere::capture_cloud_cover();
    let cloud_cover = if cloud_cover.is_finite() { cloud_cover.clamp(0.0, 1.0) } else { 0.0 };
    let any_below = lumas.iter().any(|&l| l < p25);
    let (mut sum, mut sat, mut shadow) = ([0f64; 3], 0f64, 0u64);
    let (mut lum_sum, mut chroma_sum, mut chroma_sq) = (0f64, 0f64, 0f64);
    for (px, &l) in pixels.iter().zip(&lumas) {
        if if any_below { l < p25 } else { l <= p25 } {
            let lin = [srgb_to_linear(px[0]), srgb_to_linear(px[1]), srgb_to_linear(px[2])];
            for (s, v) in sum.iter_mut().zip(lin) {
                *s += f64::from(v);
            }
            let (mx, mn) = (lin[0].max(lin[1]).max(lin[2]), lin[0].min(lin[1]).min(lin[2]));
            sat += if mx > 0.0 { f64::from((mx - mn) / mx) } else { 0.0 };
            lum_sum += f64::from(0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]);
            chroma_sum += f64::from(mx - mn);
            chroma_sq += f64::from(mx - mn) * f64::from(mx - mn);
            shadow += 1;
        }
    }
    let n = shadow.max(1) as f64;
    let shadow_mean_luminance = (lum_sum / n) as f32;
    let shadow_chroma_variance = (chroma_sq / n - (chroma_sum / n) * (chroma_sum / n)).max(0.0) as f32;
    let is_ice = |i: usize| pixels.get(i).is_some_and(|p| lumas.get(i).is_some_and(|&l| l >= ICE_LUMA) && p[2] >= p[0]);
    let (mut ice_edge_pixels, mut ice_energy) = (0u64, 0f64);
    if w >= 3 && h >= 3 {
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let i = y * w + x;
                let around = [i - 1, i + 1, i - w, i + w];
                if !is_ice(i) || around.iter().all(|&j| is_ice(j)) {
                    continue;
                }
                let at = |j: usize| f64::from(lumas.get(j).copied().unwrap_or(0));
                let lap = (4.0 * at(i) - around.iter().map(|&j| at(j)).sum::<f64>()) / (4.0 * 255.0);
                ice_energy += lap * lap;
                ice_edge_pixels += 1;
            }
        }
    }
    let ice_edge_gradient_energy = (ice_energy / ice_edge_pixels.max(1) as f64) as f32;
    let shadow_mean_linear_rgb = [(sum[0] / n) as f32, (sum[1] / n) as f32, (sum[2] / n) as f32];
    let shadow_saturation = (sat / n) as f32;
    let rect = rect.and_then(|[x, y, rw, rh]| {
        let (x, y) = (x as usize, y as usize);
        (x < w && y < h && rw > 0 && rh > 0).then(|| (x, y, (x + rw as usize).min(w), (y + rh as usize).min(h)))
    });
    let is_shadow = |l: u8| if any_below { l < p25 } else { l <= p25 };
    let rect_lighting = rect.map(|r| region_lighting(&pixels, &lumas, w, h, &is_shadow, r));
    let threshold = (STATS_SPECKLE_THRESHOLD * 255.0) as i32;
    let (mut speckles, mut rect_speckles) = (0u64, 0u64);
    let (mut edge_pixels, mut edge_laplacian_outliers) = (0u64, 0u64);
    let (mut bright_boundary_pixels, mut bright_speckles) = (0u64, 0u64);
    if w >= 3 && h >= 3 {
        let mut window = [0u8; 9];
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let mut k = 0;
                for yy in y - 1..=y + 1 {
                    for xx in x - 1..=x + 1 {
                        window[k] = lumas.get(yy * w + xx).copied().unwrap_or(0);
                        k += 1;
                    }
                }
                let c = i32::from(lumas.get(y * w + x).copied().unwrap_or(0));
                let sum: i32 = window.iter().map(|&v| i32::from(v)).sum();
                let (lo, hi) = window.iter().fold((255i32, 0i32), |(lo, hi), &v| (lo.min(i32::from(v)), hi.max(i32::from(v))));
                let range = hi - lo;
                if c >= i32::from(ICE_LUMA) && lo < i32::from(ICE_LUMA) {
                    bright_boundary_pixels += 1;
                    if (9 * c - sum).abs() > 8 * ICE_SPECKLE_LAPLACIAN {
                        bright_speckles += 1;
                    }
                }
                if range >= EDGE_RANGE {
                    edge_pixels += 1;
                    // 8c - neighbours = 9c - window sum.
                    if (9 * c - sum).abs() > 6 * range {
                        edge_laplacian_outliers += 1;
                    }
                }
                window.sort_unstable();
                if (c - i32::from(window[4])).abs() > threshold {
                    speckles += 1;
                    if rect.is_some_and(|(x0, y0, x1, y1)| x >= x0 && x < x1 && y >= y0 && y < y1) {
                        rect_speckles += 1;
                    }
                }
            }
        }
    }
    let per_mp = |n: u64, area: usize| if area == 0 { 0.0 } else { (n as f64 * 1.0e6 / area as f64) as f32 };
    Some(CaptureStats {
        shadow_pixels: shadow,
        shadow_mean_linear_rgb,
        shadow_saturation,
        speckles,
        speckle_per_megapixel: per_mp(speckles, count),
        rect_speckles: rect.map(|_| rect_speckles),
        rect_speckle_per_megapixel: rect.map(|(x0, y0, x1, y1)| per_mp(rect_speckles, (x1 - x0) * (y1 - y0))),
        pixels: count as u64,
        shadow_p5_luma,
        shadow_p10_luma,
        p10_shadow_saturation,
        edge_pixels,
        edge_laplacian_outliers,
        edge_outlier_fraction: if edge_pixels == 0 { 0.0 } else { edge_laplacian_outliers as f32 / edge_pixels as f32 },
        cloud_cover,
        overcast_shadow_tint: p10_shadow_saturation * cloud_cover,
        shadow_mean_luminance,
        shadow_chroma_variance,
        ice_edge_pixels,
        ice_edge_gradient_energy,
        rect_shadow_mean_luminance: rect_lighting.map(|r| r.0),
        rect_shadow_chroma_variance: rect_lighting.map(|r| r.1),
        rect_ice_edge_pixels: rect_lighting.map(|r| r.2),
        rect_ice_edge_gradient_energy: rect_lighting.map(|r| r.3),
        p50_luma,
        overcast_shadow_floor_ratio: shadow_floor_ratio(shadow_p10_luma, p50_luma, cloud_cover),
        bright_boundary_pixels,
        ice_edge_speckle_density: if bright_boundary_pixels == 0 { 0.0 } else { bright_speckles as f32 / bright_boundary_pixels as f32 },
    })
}

/// Encode a reference pattern (see `analyze_reference_pattern`) as a PNG, synchronously.
pub(crate) fn write_reference_png(variant: Option<&str>, path: &std::path::Path) -> Result<(), String> {
    let (rgba, w, h) = reference_rgba(variant).ok_or_else(|| "Unknown reference pattern".to_string())?;
    let image = image::RgbaImage::from_raw(w, h, rgba).ok_or_else(|| "Reference pattern size mismatch".to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Cannot create capture folder: {e}"))?;
    }
    image.save(path).map_err(|e| format!("Cannot write capture: {e}"))
}

/// Decode the PNG the capture writer produced and compute `CaptureStats`; the file is not modified.
pub(crate) fn capture_stats(path: &std::path::Path, rect: Option<[u32; 4]>) -> Result<CaptureStats, String> {
    let image = image::open(path).map_err(|e| format!("Cannot read capture: {e}"))?.to_rgba8();
    let (width, height) = image.dimensions();
    capture_stats_rgba(image.as_raw(), width, height, rect).ok_or_else(|| "Capture has no pixels".to_string())
}

/// Stats for the same fixed reference pattern `analyze_reference_pattern` uses.
/// `rect` limits the extra speckle count, as for saved captures.
pub(crate) fn reference_stats(variant: Option<&str>, rect: Option<[u32; 4]>) -> Option<CaptureStats> {
    let (rgba, w, h) = reference_rgba(variant)?;
    capture_stats_rgba(&rgba, w, h, rect)
}

impl CaptureStats {
    /// Re-evaluate the overcast tint at a given cover (clamped 0..=1; non-finite keeps the staged
    /// value). Lets a headless run, where no atmosphere is staged, judge a capture as overcast.
    pub(crate) fn with_cloud_cover(mut self, cover: Option<f32>) -> Self {
        if let Some(c) = cover.filter(|c| c.is_finite()) {
            self.cloud_cover = c.clamp(0.0, 1.0);
            self.overcast_shadow_tint = self.p10_shadow_saturation * self.cloud_cover;
            self.overcast_shadow_floor_ratio = shadow_floor_ratio(self.shadow_p10_luma, self.p50_luma, self.cloud_cover);
        }
        self
    }

    pub(crate) fn to_json(&self) -> serde_json::Value {
        serde_json::json!({"shadow_pixels":self.shadow_pixels,"shadow_mean_linear_rgb":self.shadow_mean_linear_rgb,
            "shadow_saturation":self.shadow_saturation,"speckles":self.speckles,"speckle_per_megapixel":self.speckle_per_megapixel,
            "rect_speckles":self.rect_speckles,"rect_speckle_per_megapixel":self.rect_speckle_per_megapixel,"pixels":self.pixels,
            "shadow_p5_luma":self.shadow_p5_luma,"shadow_p10_luma":self.shadow_p10_luma,"p10_shadow_saturation":self.p10_shadow_saturation,
            "edge_pixels":self.edge_pixels,"edge_laplacian_outliers":self.edge_laplacian_outliers,"edge_outlier_fraction":self.edge_outlier_fraction,
            "cloud_cover":self.cloud_cover,"overcast_shadow_tint":self.overcast_shadow_tint,
            "shadow_mean_luminance":self.shadow_mean_luminance,"shadow_chroma_variance":self.shadow_chroma_variance,
            "ice_edge_pixels":self.ice_edge_pixels,"ice_edge_gradient_energy":self.ice_edge_gradient_energy,
            "rect_shadow_mean_luminance":self.rect_shadow_mean_luminance,"rect_shadow_chroma_variance":self.rect_shadow_chroma_variance,
            "rect_ice_edge_pixels":self.rect_ice_edge_pixels,"rect_ice_edge_gradient_energy":self.rect_ice_edge_gradient_energy,
            "p50_luma":self.p50_luma,"overcast_shadow_floor_ratio":self.overcast_shadow_floor_ratio,
            "bright_boundary_pixels":self.bright_boundary_pixels,"ice_edge_speckle_density":self.ice_edge_speckle_density})
    }

    /// Per-metric `other - self` deltas.
    pub(crate) fn delta_json(&self, other: &CaptureStats) -> serde_json::Value {
        let d = |a: [f32; 3], b: [f32; 3]| [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        serde_json::json!({"shadow_mean_linear_rgb":d(self.shadow_mean_linear_rgb, other.shadow_mean_linear_rgb),
            "shadow_saturation":other.shadow_saturation - self.shadow_saturation,
            "speckle_per_megapixel":other.speckle_per_megapixel - self.speckle_per_megapixel,
            "rect_speckle_per_megapixel":self.rect_speckle_per_megapixel.zip(other.rect_speckle_per_megapixel).map(|(a, b)| b - a),
            "shadow_p5_luma":i32::from(other.shadow_p5_luma) - i32::from(self.shadow_p5_luma),
            "shadow_p10_luma":i32::from(other.shadow_p10_luma) - i32::from(self.shadow_p10_luma),
            "p10_shadow_saturation":other.p10_shadow_saturation - self.p10_shadow_saturation,
            "edge_outlier_fraction":other.edge_outlier_fraction - self.edge_outlier_fraction,
            "overcast_shadow_tint":other.overcast_shadow_tint - self.overcast_shadow_tint,
            "shadow_mean_luminance":other.shadow_mean_luminance - self.shadow_mean_luminance,
            "shadow_chroma_variance":other.shadow_chroma_variance - self.shadow_chroma_variance,
            "ice_edge_gradient_energy":other.ice_edge_gradient_energy - self.ice_edge_gradient_energy,
            "rect_shadow_mean_luminance":self.rect_shadow_mean_luminance.zip(other.rect_shadow_mean_luminance).map(|(a, b)| b - a),
            "rect_shadow_chroma_variance":self.rect_shadow_chroma_variance.zip(other.rect_shadow_chroma_variance).map(|(a, b)| b - a),
            "rect_ice_edge_gradient_energy":self.rect_ice_edge_gradient_energy.zip(other.rect_ice_edge_gradient_energy).map(|(a, b)| b - a),
            "overcast_shadow_floor_ratio":other.overcast_shadow_floor_ratio - self.overcast_shadow_floor_ratio,
            "ice_edge_speckle_density":other.ice_edge_speckle_density - self.ice_edge_speckle_density,
            // Pixel-count deltas, so a fix that moves the ice border or shadow area shows as a count change.
            "shadow_pixels":other.shadow_pixels as i64 - self.shadow_pixels as i64,
            "edge_pixels":other.edge_pixels as i64 - self.edge_pixels as i64,
            "ice_edge_pixels":other.ice_edge_pixels as i64 - self.ice_edge_pixels as i64,
            "bright_boundary_pixels":other.bright_boundary_pixels as i64 - self.bright_boundary_pixels as i64})
    }
}

/// Read-only per-pixel diff of two same-size PNGs (fixed-pose before/after check): changed pixel
/// count and fraction, largest channel difference and mean absolute luma change. Alpha is ignored.
/// Also reports the `[x, y, width, height]` box around changed pixels (null when none) and, when
/// a `region` is given, how many changed pixels fall outside it (a targeted fix should keep that 0)
/// and `contained` (true when that count is 0; null without a region).
/// `mask_out`, when given, receives a diff-mask PNG (the inputs are never modified): unchanged
/// pixels are the before luma dimmed to a quarter, changed pixels yellow inside the region (or
/// everywhere without one) and red outside it, so a stray change is visible at a glance.
pub(crate) fn capture_pixel_diff(
    before: &std::path::Path,
    after: &std::path::Path,
    region: Option<[u32; 4]>,
    mask_out: Option<&std::path::Path>,
) -> Result<serde_json::Value, String> {
    let open = |p: &std::path::Path| image::open(p).map(|i| i.to_rgba8()).map_err(|e| format!("Cannot read capture: {e}"));
    let (a, b) = (open(before)?, open(after)?);
    if a.dimensions() != b.dimensions() {
        return Ok(serde_json::json!({"same_size": false, "before_size": a.dimensions(), "after_size": b.dimensions()}));
    }
    let width = a.width().max(1);
    let (mut changed, mut max_delta, mut luma_sum, mut count) = (0u64, 0u8, 0u64, 0u64);
    let (mut outside, mut bounds) = (0u64, None::<[u32; 4]>);
    let mut mask = mask_out.map(|_| Vec::with_capacity(a.as_raw().len()));
    for (i, (pa, pb)) in a.as_raw().chunks_exact(4).zip(b.as_raw().chunks_exact(4)).enumerate() {
        let delta = (0..3).map(|c| pa[c].abs_diff(pb[c])).max().unwrap_or(0);
        let mut pixel = { let g = luma(pa) / 4; [g, g, g, 255] };
        if delta > 0 {
            let (x, y) = ((i as u64 % u64::from(width)) as u32, (i as u64 / u64::from(width)) as u32);
            changed += 1;
            // Bounds kept as [min_x, min_y, max_x, max_y] until the end.
            bounds = Some(bounds.map_or([x, y, x, y], |[x0, y0, x1, y1]| [x0.min(x), y0.min(y), x1.max(x), y1.max(y)]));
            let mut inside = true;
            if let Some([rx, ry, rw, rh]) = region {
                inside = x >= rx && y >= ry && u64::from(x) < u64::from(rx) + u64::from(rw) && u64::from(y) < u64::from(ry) + u64::from(rh);
                outside += u64::from(!inside);
            }
            pixel = if inside { [255, 255, 0, 255] } else { [255, 0, 0, 255] };
        }
        if let Some(mask) = &mut mask {
            mask.extend_from_slice(&pixel);
        }
        max_delta = max_delta.max(delta);
        luma_sum += u64::from(luma(pa).abs_diff(luma(pb)));
        count += 1;
    }
    let d = count.max(1) as f64;
    let changed_bbox = bounds.map(|[x0, y0, x1, y1]| [x0, y0, x1 - x0 + 1, y1 - y0 + 1]);
    // Mask write failures are reported in-line; the numeric diff above stays valid.
    let mask_png = match (mask_out, mask) {
        (Some(path), Some(rgba)) => Some(
            image::RgbaImage::from_raw(a.width(), a.height(), rgba)
                .ok_or_else(|| "Diff mask size mismatch".to_string())
                .and_then(|image| {
                    if let Some(parent) = path.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| format!("Cannot create capture folder: {e}"))?;
                    }
                    image.save(path).map_err(|e| format!("Cannot write diff mask: {e}"))
                })
                .map_or_else(|error| serde_json::json!({"error": error}), |()| path.display().to_string().into()),
        ),
        _ => None,
    };
    Ok(serde_json::json!({"same_size": true, "pixels": count, "changed_pixels": changed,
        "changed_fraction": changed as f64 / d, "max_channel_delta": max_delta, "mean_abs_luma_delta": luma_sum as f64 / d,
        "changed_bbox": changed_bbox, "region": region, "changed_outside_region": region.map(|_| outside),
        "contained": region.map(|_| outside == 0), "mask_png": mask_png}))
}

/// Decode a saved capture and analyse it without modifying the file.
pub(crate) fn analyze_saved(path: &std::path::Path) -> Result<CaptureMetrics, String> {
    let image = image::open(path).map_err(|e| format!("Cannot read capture: {e}"))?.to_rgba8();
    let (width, height) = image.dimensions();
    analyze_rgba(image.as_raw(), width, height).ok_or_else(|| "Capture has no pixels".to_string())
}

/// Like `analyze_saved`, limited to an `[x, y, width, height]` pixel rectangle (for example an
/// ice edge or a shadowed wall); the rectangle is clamped to the image and must keep pixels.
pub(crate) fn analyze_saved_region(path: &std::path::Path, region: Option<[u32; 4]>) -> Result<CaptureMetrics, String> {
    let Some([x, y, rw, rh]) = region else { return analyze_saved(path) };
    let image = image::open(path).map_err(|e| format!("Cannot read capture: {e}"))?.to_rgba8();
    let (width, height) = image.dimensions();
    if x >= width || y >= height {
        return Err(format!("Region starts outside the {width}x{height} capture"));
    }
    let (cw, ch) = (rw.min(width - x), rh.min(height - y));
    let crop = image::imageops::crop_imm(&image, x, y, cw, ch).to_image();
    analyze_rgba(crop.as_raw(), cw, ch).ok_or_else(|| "Region has no pixels".to_string())
}

fn write_png(job: EncodeJob) {
    let live = is_live_frame(&job.path);
    let (rgba, width, height) = if live {
        let max_width = lock_live_frame().max_width;
        downscale_rgba(job.rgba, job.width, job.height, max_width)
    } else {
        (job.rgba, job.width, job.height)
    };
    // Opt-in, read-only: pixels are inspected before encoding and never changed.
    if !live && shadow_ice_metrics_enabled() {
        if let Some(s) = capture_stats_rgba(&rgba, width, height, None) {
            println!(
                "[capture-metrics] path={} cloud_cover={:.3} p5_luma={} p10_luma={} p10_shadow_saturation={:.4} overcast_shadow_tint={:.4} edge_pixels={} edge_outliers={} edge_outlier_fraction={:.5}",
                job.path.display(), s.cloud_cover, s.shadow_p5_luma, s.shadow_p10_luma,
                s.p10_shadow_saturation, s.overcast_shadow_tint, s.edge_pixels, s.edge_laplacian_outliers, s.edge_outlier_fraction
            );
        }
    }
    let result = (|| -> anyhow::Result<()> {
        use image::ImageEncoder;
        use std::io::Write;
        // Benchmark captures are append-only. Probe on the writer thread,
        // and treat an incomplete file from an older run as missing.
        if video::bench_index(&job.path).is_some()
            && std::fs::metadata(&job.path).is_ok_and(|metadata| metadata.len() > 0)
        {
            return Ok(());
        }
        if let Some(parent) = job.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new_with_quality(
            &mut png,
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::Adaptive,
        ).write_image(&rgba, width, height, image::ExtendedColorType::Rgba8)?;
        // Publish a complete file in one rename. A stopped encoder or a bad
        // write never leaves a zero-byte frame marked as delivered.
        let mut partial = job.path.as_os_str().to_owned();
        partial.push(format!(".{}.part", std::process::id()));
        let partial = PathBuf::from(partial);
        let written = (|| -> std::io::Result<()> {
            let mut file = std::fs::File::create(&partial)?;
            file.write_all(&png)?;
            drop(file);
            std::fs::rename(&partial, &job.path)
        })();
        if written.is_err() {
            let _ = std::fs::remove_file(&partial);
        }
        written?;
        Ok(())
    })();
    acknowledge(&job.path, result.is_ok());
    if live {
        complete_live_frame(&job.path, result.as_ref().ok().map(|_| (width, height)));
    }
    match result {
        Ok(()) if !live => println!("[capture] saved {}", job.path.display()),
        Ok(()) => {}
        Err(error) => eprintln!("[capture] write failed {}: {error}", job.path.display()),
    }
}

/// Flush already-enqueued frames at a review boundary, never during drawing.
/// The FIFO barrier includes the current encode and waits at most two seconds.
/// GPU readbacks not yet handed to this writer are outside this barrier.
pub(crate) fn flush(timeout: Duration) -> bool {
    let writer = match WRITER.get() {
        None => {
            video::abort("flush before capture writer started");
            return true;
        }
        Some(Some(writer)) => writer,
        Some(None) => {
            eprintln!("[capture] flush failed: PNG writer unavailable");
            return false;
        }
    };
    let deadline = Instant::now() + timeout.min(Duration::from_secs(2));
    let (done, received) = mpsc::channel();
    let mut message = WriterMessage::Flush(done, deadline);
    loop {
        match writer.try_send(message) {
            Ok(()) => break,
            Err(mpsc::TrySendError::Full(returned)) => {
                if Instant::now() >= deadline {
                    eprintln!("[capture] flush timed out: queued frames may be unfinished");
                    video::abort("capture writer queue flush timed out");
                    return false;
                }
                message = returned;
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(mpsc::TrySendError::Disconnected(_)) => {
                eprintln!("[capture] flush failed: PNG writer disconnected");
                video::abort("capture writer disconnected during flush");
                return false;
            }
        }
    }
    match received.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(success) => success,
        Err(_) => {
            eprintln!("[capture] flush timed out: queued frames may be unfinished");
            video::abort("capture writer finalization barrier timed out");
            false
        }
    }
}

pub(super) struct PendingCapture {
    buffer: wgpu::Buffer,
    path: PathBuf,
    width: u32,
    height: u32,
    padded_row: u32,
    bgra: bool,
    sender: Option<mpsc::Sender<Result<(), wgpu::BufferAsyncError>>>,
    receiver: mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
    started: Instant,
}

impl PendingCapture {
    pub fn encode(
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        config: &wgpu::SurfaceConfiguration,
        path: PathBuf,
    ) -> Option<Self> {
        if !config.usage.contains(wgpu::TextureUsages::COPY_SRC) {
            eprintln!("[capture] surface readback is unavailable");
            cancel_live_frame(&path);
            return None;
        }
        let bgra = match config.format {
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb => true,
            wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb => false,
            _ => {
                eprintln!("[capture] unsupported surface format");
                cancel_live_frame(&path);
                return None;
            }
        };
        let padded_row = (config.width * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("visual review readback"),
            size: padded_row as u64 * config.height as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row),
                    rows_per_image: Some(config.height),
                },
            },
            wgpu::Extent3d {
                width: config.width,
                height: config.height,
                depth_or_array_layers: 1,
            },
        );
        let (sender, receiver) = mpsc::channel();
        Some(Self {
            buffer,
            path,
            width: config.width,
            height: config.height,
            padded_row,
            bgra,
            sender: Some(sender),
            receiver,
            started: Instant::now(),
        })
    }

    pub fn map(&mut self) {
        let Some(sender) = self.sender.take() else {
            eprintln!("[capture] readback already mapped");
            return;
        };
        self.buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
    }

    pub fn finish_if_ready(&self) -> bool {
        match self.receiver.try_recv() {
            Err(mpsc::TryRecvError::Empty) => {
                if self.started.elapsed() < Duration::from_secs(4) {
                    return false;
                }
                eprintln!("[capture] readback timed out: {}", self.path.display());
                acknowledge(&self.path, false);
                cancel_live_frame(&self.path);
                return true;
            }
            Ok(Ok(())) => {}
            _ => {
                eprintln!("[capture] readback failed: {}", self.path.display());
                acknowledge(&self.path, false);
                cancel_live_frame(&self.path);
                return true;
            }
        }
        let mapped = match self.buffer.slice(..).get_mapped_range() {
            Ok(mapped) => mapped,
            Err(error) => {
                eprintln!("[capture] invalid readback {}: {error}", self.path.display());
                acknowledge(&self.path, false);
                cancel_live_frame(&self.path);
                return true;
            }
        };
        let mut rgba = Vec::with_capacity((self.width * self.height * 4) as usize);
        for row in mapped.chunks_exact(self.padded_row as usize) {
            for pixel in row[..self.width as usize * 4].chunks_exact(4) {
                let rgb = if self.bgra {
                    [pixel[2], pixel[1], pixel[0]]
                } else {
                    [pixel[0], pixel[1], pixel[2]]
                };
                rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
        }
        drop(mapped);
        self.buffer.unmap();
        enqueue(EncodeJob {
            path: self.path.clone(),
            rgba,
            width: self.width,
            height: self.height,
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_writer_flush_preserves_pixels() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("voxel-capture-{}-{nonce}.png", std::process::id()));
        let pixels = vec![255, 10, 20, 255, 30, 40, 200, 255];
        enqueue(EncodeJob {
            path: path.clone(),
            rgba: pixels.clone(),
            width: 2,
            height: 1,
        });
        assert!(
            flush(Duration::from_secs(2)),
            "writer did not drain before the deadline"
        );
        let decoded = image::open(&path).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (2, 1));
        assert_eq!(decoded.into_raw(), pixels);
        std::fs::remove_file(path).unwrap();
    }
}

#[cfg(test)]
mod acknowledgement_tests {
    use super::*;
    #[test]
    fn only_matching_writer_result_completes_the_watch() {
        let path = PathBuf::from("acceptance-ack-test.png");
        watch(path.clone());
        assert_eq!(watched_result(&path), None);
        acknowledge(std::path::Path::new("different.png"), true);
        assert_eq!(watched_result(&path), None);
        acknowledge(&path, false);
        assert_eq!(watched_result(&path), Some(false));
        watch(path.clone());
        acknowledge(&path, true);
        assert_eq!(watched_result(&path), Some(true));
    }
}
