//! Adaptive cloud resolution. The cloud raymarch dominates GPU time and scales
//! with pixel count, so when measured GPU time stays over budget the governor
//! raises the cloud divisor by one step (fewer cloud pixels), and lowers it
//! again only after a long stretch with real headroom. Asymmetric windows keep
//! it from oscillating, since every change recreates the cloud targets.

/// GPU pass total above this (ms) counts as over budget.
const OVER_MS: f32 = 14.0;
/// GPU pass total below this (ms) counts as headroom.
const UNDER_MS: f32 = 8.0;
const OVER_SECONDS: f32 = 1.5;
const UNDER_SECONDS: f32 = 10.0;
/// Frames longer than this are hitches (streaming, load), not sustained cost.
const HITCH_MS: f32 = 60.0;
pub const MAX_BUMP: u32 = 2;

#[derive(Debug, Default)]
pub struct CloudGovernor {
    over_s: f32,
    under_s: f32,
    bump: u32,
}

impl CloudGovernor {
    pub fn bump(&self) -> u32 {
        self.bump
    }

    /// Terrain/shadow uploads should not reduce cloud detail when the march
    /// itself is already cheap. Only sustained reducible work pays for a drop.
    pub fn update_cloud_cost(&mut self, gpu_ms: f32, cloud_ms: f32, dt: f32) -> bool {
        if !cloud_ms.is_finite() || cloud_ms < 0.0 { return false; }
        if gpu_ms > OVER_MS && cloud_ms < 3.0 {
            self.over_s=0.0;
            self.under_s=0.0;
            return false;
        }
        self.update(gpu_ms,dt)
    }

    /// Feed one frame. `gpu_ms` is the measured GPU pass total, `dt` the
    /// wall-clock seconds the frame took. Returns true when the bump changed.
    pub fn update(&mut self, gpu_ms: f32, dt: f32) -> bool {
        if !gpu_ms.is_finite() || gpu_ms <= 0.0 || gpu_ms > HITCH_MS || !dt.is_finite() || dt <= 0.0 {
            return false;
        }
        let dt = dt.min(0.25);
        if gpu_ms > OVER_MS {
            self.over_s += dt;
            self.under_s = 0.0;
        } else if gpu_ms < UNDER_MS {
            self.under_s += dt;
            self.over_s = 0.0;
        } else {
            self.over_s = (self.over_s - dt).max(0.0);
            self.under_s = (self.under_s - dt).max(0.0);
        }
        if self.over_s >= OVER_SECONDS && self.bump < MAX_BUMP {
            self.bump += 1;
            self.over_s = 0.0;
            return true;
        }
        if self.under_s >= UNDER_SECONDS && self.bump > 0 {
            self.bump -= 1;
            self.under_s = 0.0;
            return true;
        }
        false
    }
}

// ---- Pacer-driven cloud march step tier (opt-in `--pacer-cloud-step-tier`).
// Tier 0 keeps the fixed step budget; tiers 1 and 2 scale every layer's march
// budget to 0.75x and 0.5x. Driven by the frame pacer's smoothed GPU ms with a
// 30-frame hysteresis, independent of the resolution bump above.

use std::sync::atomic::{AtomicI32, AtomicU32, AtomicU64, Ordering};

/// Share of the per-layer march step budget kept at each tier.
pub const STEP_TIERS: [f32; 3] = [1.0, 0.75, 0.5];
/// Smoothed GPU frame ms above which the tier steps down, below which it steps up.
const STEP_DOWN_MS: f32 = 1000.0 / 60.0;
const STEP_UP_MS: f32 = 12.0;
/// Consecutive frames on one side of a threshold before a tier move.
pub const STEP_HYSTERESIS: i32 = 30;
static STEP_TIER: AtomicU32 = AtomicU32::new(0);
/// Signed run: positive counts over-budget frames, negative counts relaxed ones.
static STEP_RUN: AtomicI32 = AtomicI32::new(0);
static STEP_MOVES: AtomicU64 = AtomicU64::new(0);

/// `--pacer-cloud-step-tier` startup flag (default off), parsed once.
pub(crate) fn step_tier_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--pacer-cloud-step-tier"))
}

/// `(tier, run, smoothed_ms) -> (next tier, next run, moved)`.
pub(crate) fn step_tier_decide(tier: u32, run: i32, smoothed_ms: f32) -> (u32, i32, bool) {
    if !smoothed_ms.is_finite() || smoothed_ms <= 0.0 {
        return (tier, run, false);
    }
    let run = if smoothed_ms > STEP_DOWN_MS {
        run.max(0).saturating_add(1)
    } else if smoothed_ms < STEP_UP_MS {
        run.min(0).saturating_sub(1)
    } else {
        0
    };
    let max_tier = (STEP_TIERS.len() - 1) as u32;
    if run >= STEP_HYSTERESIS && tier < max_tier {
        return (tier + 1, 0, true);
    }
    if run <= -STEP_HYSTERESIS && tier > 0 {
        return (tier - 1, 0, true);
    }
    (tier, run.clamp(-STEP_HYSTERESIS, STEP_HYSTERESIS), false)
}

/// Feed one rendered frame's smoothed GPU ms. No-op while the flag is off.
pub(crate) fn step_tier_update(smoothed_ms: f32) {
    if !step_tier_enabled() {
        return;
    }
    let tier = STEP_TIER.load(Ordering::Relaxed);
    let run = STEP_RUN.load(Ordering::Relaxed);
    let (next, run, moved) = step_tier_decide(tier, run, smoothed_ms);
    STEP_TIER.store(next, Ordering::Relaxed);
    STEP_RUN.store(run, Ordering::Relaxed);
    if moved {
        STEP_MOVES.fetch_add(1, Ordering::Relaxed);
        eprintln!(
            "[cloud-governor] march step tier {next} scale={} (smoothed gpu {smoothed_ms:.1} ms)",
            STEP_TIERS.get(next as usize).copied().unwrap_or(1.0)
        );
    }
}

/// Active step tier for the camera uniform: always 0 while the flag is off.
pub(crate) fn step_tier() -> u32 {
    if step_tier_enabled() { STEP_TIER.load(Ordering::Relaxed).min((STEP_TIERS.len() - 1) as u32) } else { 0 }
}

/// Per-tier GPU sample tallies (frames, cloud raymarch µs, pass total µs) so the
/// tier A/B reads mean cloud and frame GPU ms per active tier from one run.
static TIER_FRAMES: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];
static TIER_CLOUD_US: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];
static TIER_FRAME_US: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

/// Record one valid GPU sample under the active tier. No-op while the flag is off.
pub(crate) fn step_tier_sample(cloud_ms: f32, frame_ms: f32) {
    if !step_tier_enabled() || !cloud_ms.is_finite() || !frame_ms.is_finite() || cloud_ms < 0.0 || frame_ms <= 0.0 {
        return;
    }
    let tier = step_tier() as usize;
    let (Some(frames), Some(cloud), Some(frame)) =
        (TIER_FRAMES.get(tier), TIER_CLOUD_US.get(tier), TIER_FRAME_US.get(tier))
    else {
        return;
    };
    let to_us = |ms: f32| (f64::from(ms) * 1000.0).round().clamp(0.0, 1.0e9) as u64;
    frames.fetch_add(1, Ordering::Relaxed);
    cloud.fetch_add(to_us(cloud_ms), Ordering::Relaxed);
    frame.fetch_add(to_us(frame_ms), Ordering::Relaxed);
}

fn tier_means_report() -> Vec<serde_json::Value> {
    (0..STEP_TIERS.len())
        .map(|i| {
            let n = TIER_FRAMES[i].load(Ordering::Relaxed);
            let mean = |sum: &AtomicU64| {
                if n == 0 { 0.0 } else { (sum.load(Ordering::Relaxed) as f64 / n as f64).round() / 1000.0 }
            };
            serde_json::json!({"tier":i,"scale":STEP_TIERS[i],"frames":n,
                "mean_cloud_gpu_ms":mean(&TIER_CLOUD_US[i]),"mean_frame_gpu_ms":mean(&TIER_FRAME_US[i])})
        })
        .collect()
}

/// `{enabled, tier, scale, run, moves, down_ms, up_ms, hysteresis, per_tier}` for render telemetry.
pub(crate) fn step_tier_report() -> serde_json::Value {
    let tier = step_tier();
    serde_json::json!({"enabled":step_tier_enabled(),"tier":tier,
        "scale":STEP_TIERS.get(tier as usize).copied().unwrap_or(1.0),
        "run":STEP_RUN.load(Ordering::Relaxed),"moves":STEP_MOVES.load(Ordering::Relaxed),
        "down_ms":STEP_DOWN_MS,"up_ms":STEP_UP_MS,"hysteresis":STEP_HYSTERESIS,
        "per_tier":tier_means_report()})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raises_after_sustained_load_only() {
        let mut g = CloudGovernor::default();
        for _ in 0..60 {
            g.update(30.0, 0.016);
        }
        assert_eq!(g.bump(), 0, "under a second is not sustained");
        for _ in 0..60 {
            g.update(30.0, 0.016);
        }
        assert_eq!(g.bump(), 1);
    }

    #[test]
    fn hitch_does_not_count() {
        let mut g = CloudGovernor::default();
        for _ in 0..200 {
            g.update(120.0, 0.12);
        }
        assert_eq!(g.bump(), 0);
    }

    #[test]
    fn recovers_slowly_and_caps() {
        let mut g = CloudGovernor::default();
        for _ in 0..2000 {
            g.update(30.0, 0.016);
        }
        assert_eq!(g.bump(), MAX_BUMP);
        for _ in 0..300 {
            g.update(5.0, 0.016);
        }
        assert_eq!(g.bump(), MAX_BUMP, "4.8 s of headroom must not release");
        for _ in 0..2000 {
            g.update(5.0, 0.016);
        }
        assert_eq!(g.bump(), 0);
    }
}
