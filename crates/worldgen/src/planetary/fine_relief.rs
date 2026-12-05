//! Generator 295 fine relief between the solved surface and the voxel.
//!
//! The history solve resolves ranges, valleys and drainage at a few hundred
//! metres. Generators from 280 on then add only a 7 m, half-metre ripple, so
//! ground between rivers reads as a flat sheet. This module adds the missing
//! decametre forms from the rock and cover the solve already knows:
//! rolling ground everywhere, knolls and tors on hard rock, kettle hollows on
//! formerly glaciated and thickly covered ground, skerries, stacks and coves
//! on rocky shores, and dune ridges behind sandy beaches.
//!
//! All wavelengths are body metres. Octaves finer than the sample footprint
//! are filtered so the horizon and the voxel columns agree.
use super::{SEA, noise, smooth};
use glam::DVec3;

/// Rock and cover at the sample point, from the solve.
pub(super) struct Ground {
    pub collision: f64,
    pub rift: f64,
    pub former_ice: f64,
    /// Mobile cover thickness, metres.
    pub sediment_m: f64,
    /// Solved surface slope, m/m.
    pub slope: f64,
    pub wet: f64,
}

impl Ground {
    /// Resistant bedrock near the surface, 0..1.
    fn hard(&self) -> f64 {
        (self.collision.clamp(0.0, 1.0) * 0.8 + self.rift.clamp(0.0, 1.0) * 0.5
            + self.former_ice.clamp(0.0, 1.0) * 0.4).min(1.0)
    }
    /// Thick loose cover, 0..1.
    fn soft(&self) -> f64 { smooth(4.0, 30.0, self.sediment_m) }
}

fn filtered(wavelength: f64, footprint: f64) -> f64 {
    1.0 - smooth(wavelength * 0.25, wavelength * 2.0, footprint)
}

/// Ridge lines of one noise octave, 0..1, sharpened by `power`.
fn ridge(seed: u32, p: DVec3, wavelength: f64, salt: u32, power: i32) -> f64 {
    (1.0 - (noise(seed, p / wavelength, salt) * 2.0 - 1.0).abs()).powi(power)
}

/// Height change on dry land, metres. The caller fades it at rivers and the sea.
pub(super) fn upland(seed: u32, p: DVec3, footprint: f64, g: &Ground) -> f64 {
    let f = |w: f64| filtered(w, footprint);
    if f(96.0) <= 0.0 { return 0.0; }
    let (hard, soft) = (g.hard(), g.soft());
    let steep = smooth(0.04, 0.35, g.slope);
    let roll = (noise(seed, p / 96.0, 295_001) - 0.5) * f(96.0)
        + (noise(seed, p / 41.0, 295_003) - 0.5) * 0.55 * f(41.0)
        + (noise(seed, p / 17.0, 295_007) - 0.5) * 0.30 * f(17.0);
    let roll = roll * (3.0 + 4.5 * steep + 3.0 * hard - 1.2 * soft);
    let knoll = ridge(seed, p, 58.0, 295_011, 3) * f(58.0)
        * (1.5 + 6.0 * hard + 3.0 * steep) * (1.0 - 0.7 * soft);
    // Tors stand in clusters, on hard rock only.
    let cluster = smooth(0.55, 0.80, noise(seed, p / 130.0, 295_013));
    let tor = ridge(seed, p, 21.0, 295_017, 3) * cluster * hard * 4.0 * f(21.0);
    let dell = smooth(0.72, 0.90, noise(seed, p / 74.0, 295_019)) * f(74.0)
        * (0.8 + 1.6 * g.former_ice.clamp(0.0, 1.0) + 0.6 * soft);
    let whale = if g.former_ice > 0.2 { glacial_whalebacks(seed, p, footprint, g) } else { 0.0 };
    roll + knoll + tor - dell + micro_ledges(seed, p, footprint, hard, steep, soft) + whale
        + slump_steps(seed, p, footprint, g) + joint_clefts(seed, p, footprint, g)
}

/// Bedrock joint cleft switch; off by default. Set once at startup
/// (`--fine-relief-joint-clefts`) before any chunk generates. Off leaves
/// terrain byte-identical (no new gate).
static JOINT_CLEFTS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add meter-scale joint clefts to hard, thinly covered slopes (startup only).
pub fn set_fine_relief_joint_clefts(on: bool) {
    JOINT_CLEFTS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

thread_local! {
    /// Probe-only override of the joint cleft switch on this thread.
    static JOINT_CLEFTS_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static JOINT_STATS: std::cell::Cell<JointCleftStats> = const { std::cell::Cell::new(SlumpStepStats {
        evaluated: 0, active: 0, capped: 0, sum_abs_m: 0.0, max_abs_m: 0.0,
        footprint_zero: 0, ground_zero: 0, raised: 0, sum_weight: 0.0,
        fine_live: 0, sum_coarse_abs: 0.0, sum_fine_abs: 0.0 }) };
}

fn with_joint_clefts<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = JOINT_CLEFTS_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    JOINT_CLEFTS_FORCE.with(|c| c.set(prev));
    out
}

/// Cap of the joint cleft term, metres.
pub const JOINT_CLEFT_CAP_M: f64 = 0.85;

/// Joint cleft tallies share the slump step layout.
pub type JointCleftStats = SlumpStepStats;

/// Intersecting ridged 11 m and 5 m cleft sets cut into hard (> 0.35),
/// sloping (> 0.18), thinly covered (< 6 m) ground. Both are
/// footprint-filtered, so horizon samples (footprint >= 22 m) get exactly
/// zero; exactly 0 while the switch is off.
fn joint_clefts(seed: u32, p: DVec3, footprint: f64, g: &Ground) -> f64 {
    let force = JOINT_CLEFTS_FORCE.with(|c| c.get());
    if !force.unwrap_or_else(|| JOINT_CLEFTS_ON.load(std::sync::atomic::Ordering::Relaxed)) { return 0.0; }
    let probing = force.is_some();
    let (f11, f5) = (filtered(11.0, footprint), filtered(5.0, footprint));
    let weight = if g.hard() > 0.35 && g.slope > 0.18 && g.sediment_m < 6.0 {
        smooth(0.35, 0.6, g.hard()) * smooth(0.18, 0.4, g.slope) * (1.0 - smooth(3.0, 6.0, g.sediment_m))
    } else { 0.0 };
    if f11 <= 0.0 || weight <= 0.0 {
        if probing { JOINT_STATS.with(|s| { let mut v = s.get(); v.evaluated += 1; s.set(v); }); }
        return 0.0;
    }
    // Two joint sets per scale, offset salts so they cross; ridge^4 averages
    // 1/5, so centring it leaves narrow cuts with gently raised blocks between.
    let set = |w: f64, a: u32, b: u32| ridge(seed, p, w, a, 4).max(ridge(seed, p * 1.07, w, b, 4)) - 0.3;
    let raw = -(set(11.0, 295_401, 295_403) * f11 + set(5.0, 295_405, 295_407) * 0.6 * f5) * 1.5 * weight;
    let out = raw.clamp(-JOINT_CLEFT_CAP_M, JOINT_CLEFT_CAP_M);
    if probing {
        JOINT_STATS.with(|s| {
            let mut v = s.get();
            v.evaluated += 1;
            v.active += 1;
            if raw.abs() > JOINT_CLEFT_CAP_M { v.capped += 1; }
            v.sum_abs_m += out.abs();
            v.max_abs_m = v.max_abs_m.max(out.abs());
            s.set(v);
        });
    }
    out
}

/// Tallies from the "on" pass of the last `joint_clefts_ab_probe` on this thread.
pub fn joint_clefts_last_stats() -> JointCleftStats {
    JOINT_STATS.with(|s| s.get())
}

/// Same-grid joint cleft A/B: the probe with `--fine-relief-joint-clefts`
/// forced off, then on, on this thread only, sampling uncached columns.
/// `None` below gate 736. Re-centres like `slump_steps_ab_probe`.
pub fn joint_clefts_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, (i32, i32))> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let run = |x: i32, z: i32| {
        let off = with_joint_clefts(false, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        JOINT_STATS.with(|s| s.set(JointCleftStats::default()));
        let on = with_joint_clefts(true, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        (off, on)
    };
    let (off, on) = run(cx, cz);
    if off != on { return Some((off, on, (cx, cz))); }
    let differs = |x: i32, z: i32| {
        let a = with_joint_clefts(false, || crate::sample_column_uncached(cfg, x, z));
        let b = with_joint_clefts(true, || crate::sample_column_uncached(cfg, x, z));
        a.height != b.height || a.surface != b.surface || a.filler != b.filler
    };
    let vm = f64::from(cfg.voxel_meters()).max(0.01);
    let stride = ((512.0 / vm).round() as i32).max(1);
    for ring in 1..=16i32 {
        for j in -ring..=ring {
            for i in -ring..=ring {
                if i.abs() != ring && j.abs() != ring { continue; }
                let (x, z) = (cx.saturating_add(i * stride), cz.saturating_add(j * stride));
                if differs(x, z) {
                    let (off, on) = run(x, z);
                    return Some((off, on, (x, z)));
                }
            }
        }
    }
    Some((off, on, (cx, cz)))
}

/// Footprint check of the joint cleft term on a `radius`/`step` grid round
/// (`cx`, `cz`): ground tops with the term forced off and on at a near
/// footprint of 1 m and a horizon footprint of 22 m. Returns
/// (samples, near_changed, near_max_abs_m, horizon_changed, horizon_max_abs_m);
/// the horizon pair should stay 0. Grid is capped at 64 x 64 samples.
pub fn joint_clefts_footprint_check(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> (u32, u32, f64, u32, f64) {
    let step = step.max(1);
    let n = (radius.max(0) / step).min(32);
    let (mut samples, mut near, mut near_max, mut far, mut far_max) = (0u32, 0u32, 0.0f64, 0u32, 0.0f64);
    let top = |x: f32, z: f32, fp: f32, on: bool| with_joint_clefts(on, || f64::from(super::ground(cfg, x, z, fp).top_m));
    for j in -n..=n {
        for i in -n..=n {
            let x = cx.saturating_add(i.saturating_mul(step)) as f32;
            let z = cz.saturating_add(j.saturating_mul(step)) as f32;
            samples += 1;
            let d = (top(x, z, 1.0, true) - top(x, z, 1.0, false)).abs();
            if d > 0.0 { near += 1; near_max = near_max.max(d); }
            let d = (top(x, z, 22.0, true) - top(x, z, 22.0, false)).abs();
            if d > 0.0 { far += 1; far_max = far_max.max(d); }
        }
    }
    (samples, near, near_max, far, far_max)
}

/// Near-field roughness of the joint cleft term within 64 m of (`cx`, `cz`):
/// 1 m footprint ground tops on a 4 m grid, each compared with its +1 m x
/// and z neighbours, with the term forced off and on. Returns
/// `[off, on]` pairs of (mean_abs_gradient, riser_fraction) where a riser is
/// a 1 m neighbour step of at least one voxel; plus the sample count.
pub fn joint_clefts_near_roughness(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32) -> (u32, [(f64, f64); 2]) {
    let vm = f64::from(cfg.voxel_meters()).max(0.01);
    let mut out = [(0.0f64, 0.0f64); 2];
    let mut samples = 0u32;
    for (k, on) in [false, true].into_iter().enumerate() {
        let top = |x: f32, z: f32| with_joint_clefts(on, || f64::from(super::ground(cfg, x, z, 1.0).top_m));
        let (mut grad, mut risers, mut pairs) = (0.0f64, 0u32, 0u32);
        samples = 0;
        for j in -16i32..=16 {
            for i in -16i32..=16 {
                if i * i + j * j > 256 { continue; }
                let x = cx.saturating_add(i * 4) as f32;
                let z = cz.saturating_add(j * 4) as f32;
                samples += 1;
                let h = top(x, z);
                for d in [top(x + 1.0, z) - h, top(x, z + 1.0) - h] {
                    pairs += 1;
                    grad += d.abs();
                    if d.abs() >= vm { risers += 1; }
                }
            }
        }
        let n = f64::from(pairs.max(1));
        out[k] = (grad / n, f64::from(risers) / n);
    }
    (samples, out)
}

/// Wet-slope slump step switch; off by default. Set once at startup
/// (`--fine-relief-slump-steps`) before any chunk generates. Off leaves
/// terrain byte-identical (no new gate).
static SLUMP_STEPS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add meter-scale slump and solifluction benches to wet, soft slopes (startup only).
pub fn set_fine_relief_slump_steps(on: bool) {
    SLUMP_STEPS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the startup slump step switch is on for normal generation
/// (ignores the probe-only thread override).
pub fn fine_relief_slump_steps_enabled() -> bool {
    SLUMP_STEPS_ON.load(std::sync::atomic::Ordering::Relaxed)
}

thread_local! {
    /// Probe-only override of the slump step switch on this thread.
    static SLUMP_STEPS_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

fn with_slump_steps<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = SLUMP_STEPS_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    SLUMP_STEPS_FORCE.with(|c| c.set(prev));
    out
}

/// Cap of the slump step term, metres.
const SLUMP_STEP_CAP_M: f64 = 0.9;

/// Ridged 14 m and 6 m bench octaves on wet, soft, sloping cover. Both are
/// footprint-filtered, so horizon samples (footprint >= 28 m) get exactly
/// zero; exactly 0 while the switch is off.
fn slump_steps(seed: u32, p: DVec3, footprint: f64, g: &Ground) -> f64 {
    let on = SLUMP_STEPS_FORCE.with(|c| c.get())
        .unwrap_or_else(|| SLUMP_STEPS_ON.load(std::sync::atomic::Ordering::Relaxed));
    if !on { return 0.0; }
    let (f14, f6) = (filtered(14.0, footprint), filtered(6.0, footprint));
    let weight = g.soft() * smooth(0.08, 0.35, g.slope) * (0.35 + 0.65 * g.wet.clamp(0.0, 1.0));
    let probing = SLUMP_STEPS_FORCE.with(|c| c.get()).is_some();
    if f14 <= 0.0 || weight <= 0.0 {
        if probing {
            SLUMP_STATS.with(|s| {
                let mut v = s.get();
                v.evaluated += 1;
                if f14 <= 0.0 { v.footprint_zero += 1; } else { v.ground_zero += 1; }
                s.set(v);
            });
        }
        return 0.0;
    }
    // Ridge^2 averages 1/3; centre it so benches stand out and scarps notch in.
    let coarse = (ridge(seed, p, 14.0, 295_301, 2) - 1.0 / 3.0) * f14;
    let fine = (ridge(seed, p, 6.0, 295_303, 2) - 1.0 / 3.0) * 0.6 * f6;
    let raw = (coarse + fine) * 1.6 * weight;
    let out = raw.clamp(-SLUMP_STEP_CAP_M, SLUMP_STEP_CAP_M);
    if probing {
        SLUMP_STATS.with(|s| {
            let mut v = s.get();
            v.evaluated += 1;
            v.active += 1;
            if raw.abs() > SLUMP_STEP_CAP_M { v.capped += 1; }
            if out > 0.0 { v.raised += 1; }
            v.sum_weight += weight;
            if f6 > 0.0 { v.fine_live += 1; }
            v.sum_coarse_abs += coarse.abs();
            v.sum_fine_abs += fine.abs();
            v.sum_abs_m += out.abs();
            v.max_abs_m = v.max_abs_m.max(out.abs());
            s.set(v);
        });
    }
    out
}

/// Slump term tallies gathered on this thread while a probe forces the
/// switch (normal generation never records). `active` counts samples with
/// near-field footprint and wet, soft, sloping ground; `capped` those the
/// 0.9 m cap clipped.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SlumpStepStats {
    pub evaluated: u32,
    pub active: u32,
    pub capped: u32,
    pub sum_abs_m: f64,
    pub max_abs_m: f64,
    /// Samples zeroed by the footprint filter (horizon-scale, >= 14 m cut-off).
    pub footprint_zero: u32,
    /// Near-field samples zeroed because ground is dry, hard or flat.
    pub ground_zero: u32,
    /// Touched samples lifted into a bench (positive offset); the rest notch in.
    pub raised: u32,
    /// Sum of the wet/soft/slope weight over touched samples.
    pub sum_weight: f64,
    /// Touched samples where the 6 m octave survives the footprint filter.
    pub fine_live: u32,
    /// Sum of |14 m octave| before weighting over touched samples.
    pub sum_coarse_abs: f64,
    /// Sum of |6 m octave| before weighting over touched samples.
    pub sum_fine_abs: f64,
}

impl SlumpStepStats {
    /// Share of touched samples where the 6 m benches are live (finest footprint).
    pub fn fine_live_fraction(&self) -> f64 {
        if self.active == 0 { 0.0 } else { f64::from(self.fine_live) / f64::from(self.active) }
    }
    /// Share of the unweighted bench amplitude carried by the 6 m octave.
    pub fn fine_share(&self) -> f64 {
        let total = self.sum_coarse_abs + self.sum_fine_abs;
        if total <= 0.0 { 0.0 } else { self.sum_fine_abs / total }
    }
    /// Share of touched samples lifted (benches) rather than notched (scarps).
    pub fn raised_fraction(&self) -> f64 {
        if self.active == 0 { 0.0 } else { f64::from(self.raised) / f64::from(self.active) }
    }
    /// Mean wet/soft/slope weight over touched samples.
    pub fn mean_weight(&self) -> f64 {
        if self.active == 0 { 0.0 } else { self.sum_weight / f64::from(self.active) }
    }
    /// Share of touched samples the 0.9 m cap clipped.
    pub fn capped_fraction(&self) -> f64 {
        if self.active == 0 { 0.0 } else { f64::from(self.capped) / f64::from(self.active) }
    }
    /// Share of evaluated samples fine enough (footprint < 28 m) to carry benches.
    pub fn near_field_fraction(&self) -> f64 {
        if self.evaluated == 0 { 0.0 } else { f64::from(self.evaluated - self.footprint_zero.min(self.evaluated)) / f64::from(self.evaluated) }
    }
    /// Share of evaluated upland samples the term touched.
    pub fn active_fraction(&self) -> f64 {
        if self.evaluated == 0 { 0.0 } else { f64::from(self.active) / f64::from(self.evaluated) }
    }
    /// Mean absolute offset over touched samples, metres.
    pub fn mean_abs_m(&self) -> f64 {
        if self.active == 0 { 0.0 } else { self.sum_abs_m / f64::from(self.active) }
    }
}

thread_local! {
    static SLUMP_STATS: std::cell::Cell<SlumpStepStats> = const { std::cell::Cell::new(SlumpStepStats {
        evaluated: 0, active: 0, capped: 0, sum_abs_m: 0.0, max_abs_m: 0.0,
        footprint_zero: 0, ground_zero: 0, raised: 0, sum_weight: 0.0,
        fine_live: 0, sum_coarse_abs: 0.0, sum_fine_abs: 0.0 }) };
}

/// Tallies from the "on" pass of the last `slump_steps_ab_probe` on this thread.
pub fn slump_steps_last_stats() -> SlumpStepStats {
    SLUMP_STATS.with(|s| s.get())
}

/// Glacial whaleback switch; off by default. Set once at startup
/// (`--fine-relief-glacial-whalebacks`) before any chunk generates. Off
/// leaves terrain byte-identical (no new gate).
static GLACIAL_WHALEBACKS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add ice-flow-aligned whaleback ridges to formerly glaciated upland (startup only).
pub fn set_fine_relief_glacial_whalebacks(on: bool) {
    GLACIAL_WHALEBACKS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

thread_local! {
    /// Probe-only override of the whaleback switch on this thread.
    static GLACIAL_WHALEBACKS_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

fn with_glacial_whalebacks<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = GLACIAL_WHALEBACKS_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    GLACIAL_WHALEBACKS_FORCE.with(|c| c.set(prev));
    out
}

/// Peak-to-trough height of a whaleback, metres.
const WHALEBACK_AMPLITUDE_M: f64 = 2.6;

/// Stoss-and-lee whalebacks: a 28 m wave across one seeded ice-flow axis,
/// rising gently over 70% of each period (stoss) and dropping steeply on the
/// lee, crests bent by a slow warp and broken into elongated segments.
/// Footprint-filtered at 28 m so horizon and voxel columns agree; damped on
/// thick cover; exactly 0 while the switch is off.
fn glacial_whalebacks(seed: u32, p: DVec3, footprint: f64, g: &Ground) -> f64 {
    let on = GLACIAL_WHALEBACKS_FORCE.with(|c| c.get())
        .unwrap_or_else(|| GLACIAL_WHALEBACKS_ON.load(std::sync::atomic::Ordering::Relaxed));
    if !on { return 0.0; }
    let f = filtered(28.0, footprint);
    let weight = smooth(0.2, 0.6, g.former_ice) * (1.0 - g.soft());
    let probing = GLACIAL_WHALEBACKS_FORCE.with(|c| c.get()).is_some();
    if probing { WHALEBACK_STATS.with(|s| { let mut v = s.get(); v.glaciated += 1; s.set(v); }); }
    if f <= 0.0 || weight <= 0.0 { return 0.0; }
    // One flow axis per seed, from fixed noise lattice samples.
    let axis = DVec3::new(
        noise(seed, DVec3::new(0.5, 1.5, 2.5), 295_201) - 0.5,
        noise(seed, DVec3::new(3.5, 0.5, 1.5), 295_202) - 0.5,
        noise(seed, DVec3::new(1.5, 2.5, 0.5), 295_203) - 0.5,
    ).try_normalize().unwrap_or(DVec3::X);
    let warp = (noise(seed, p / 90.0, 295_205) - 0.5) * 0.8;
    // Phase is arc distance from the axis pole along the surface, so ice
    // flows along meridians away from it and the crest spacing stays 28 m
    // everywhere (a plain `p.dot(axis)` stretches it by 1/sin(colatitude)).
    let n = p.try_normalize().unwrap_or(DVec3::Y);
    let arc = n.cross(axis).length().atan2(n.dot(axis)) * p.length();
    let t = (arc / 28.0 + warp).rem_euclid(1.0);
    const STOSS: f64 = 0.7;
    let tri = if t < STOSS { t / STOSS } else { (1.0 - t) / (1.0 - STOSS) };
    let profile = tri * tri * (3.0 - 2.0 * tri) - 0.5;
    let segment = smooth(0.35, 0.65, noise(seed, p / 64.0, 295_207));
    let out = profile * segment * WHALEBACK_AMPLITUDE_M * weight * f;
    if probing && out != 0.0 {
        WHALEBACK_STATS.with(|s| {
            let mut v = s.get();
            v.active += 1;
            v.sum_abs_m += out.abs();
            v.max_abs_m = v.max_abs_m.max(out.abs());
            s.set(v);
        });
    }
    out
}

/// Whaleback term tallies gathered on this thread while a probe forces the
/// switch (normal generation never records). `glaciated` counts upland
/// samples with former ice above 0.2; `active` those the term moved.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WhalebackStats {
    pub glaciated: u32,
    pub active: u32,
    pub sum_abs_m: f64,
    pub max_abs_m: f64,
}

impl WhalebackStats {
    /// Share of glaciated samples the term moved.
    pub fn active_fraction(&self) -> f64 {
        if self.glaciated == 0 { 0.0 } else { f64::from(self.active) / f64::from(self.glaciated) }
    }
    /// Mean absolute offset over moved samples, metres.
    pub fn mean_abs_m(&self) -> f64 {
        if self.active == 0 { 0.0 } else { self.sum_abs_m / f64::from(self.active) }
    }
}

thread_local! {
    static WHALEBACK_STATS: std::cell::Cell<WhalebackStats> = const { std::cell::Cell::new(WhalebackStats {
        glaciated: 0, active: 0, sum_abs_m: 0.0, max_abs_m: 0.0 }) };
}

/// Tallies from the "on" pass of the last `glacial_whalebacks_ab_probe` on this thread.
pub fn glacial_whalebacks_last_stats() -> WhalebackStats {
    WHALEBACK_STATS.with(|s| s.get())
}

/// Micro-ledge switch; off by default. Set once at startup
/// (`--fine-relief-micro-ledges`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate).
static MICRO_LEDGES_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add meter-scale hard-rock ledges to steep upland (startup only).
pub fn set_fine_relief_micro_ledges(on: bool) {
    MICRO_LEDGES_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

thread_local! {
    /// Probe-only override of the micro-ledge switch on this thread.
    static MICRO_LEDGES_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

fn with_micro_ledges<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = MICRO_LEDGES_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    MICRO_LEDGES_FORCE.with(|c| c.set(prev));
    out
}

/// Cap of the micro-ledge term, metres.
const MICRO_LEDGE_CAP_M: f64 = 1.4;

/// Ridged 5.5 m and 11 m outcrop octaves on steep, bare, hard rock. Both
/// octaves are footprint-filtered, so horizon samples (footprint >= 22 m)
/// get exactly zero and only near-field columns change.
fn micro_ledges(seed: u32, p: DVec3, footprint: f64, hard: f64, steep: f64, soft: f64) -> f64 {
    let on = MICRO_LEDGES_FORCE.with(|c| c.get())
        .unwrap_or_else(|| MICRO_LEDGES_ON.load(std::sync::atomic::Ordering::Relaxed));
    if !on { return 0.0; }
    let (f11, f5) = (filtered(11.0, footprint), filtered(5.5, footprint));
    let weight = hard * steep * (1.0 - soft);
    if f11 <= 0.0 || weight <= 0.0 { return 0.0; }
    // Ridge^2 averages 1/3; centre it so ledges stand out and notch in.
    let coarse = (ridge(seed, p, 11.0, 295_101, 2) - 1.0 / 3.0) * f11;
    let fine = (ridge(seed, p, 5.5, 295_103, 2) - 1.0 / 3.0) * 0.6 * f5;
    ((coarse + fine) * 2.2 * weight).clamp(-MICRO_LEDGE_CAP_M, MICRO_LEDGE_CAP_M)
}

/// Cap of the imbricate riser reinforcement, metres.
const SPLAY_RISER_CAP_M: f64 = 1.8;

/// Riser reinforcement matched to the `--tilted-imbricate-splay` thrust ramps
/// (gate 736+, the caller checks the gate): at each ramp front the toe sinks
/// and the lip rises by up to 1.8 m on hard, steep, bare rock, so the bed the
/// ramp repeats stands as a riser. Footprint-filtered at 30 m, so horizon
/// samples get exactly zero; exactly 0 while the switch is off.
pub(super) fn splay_risers(seed: u32, p: DVec3, footprint: f64, g: &Ground) -> f64 {
    let cue = super::tilted::imbricate_riser(seed, p);
    if cue == 0.0 { return 0.0; }
    let f = filtered(30.0, footprint);
    let weight = g.hard() * smooth(0.04, 0.35, g.slope) * (1.0 - g.soft());
    if f <= 0.0 || weight <= 0.0 { return 0.0; }
    (cue * SPLAY_RISER_CAP_M * weight * f).clamp(-SPLAY_RISER_CAP_M, SPLAY_RISER_CAP_M)
}

/// Height change in the shore band for solved height `h`, metres.
pub(super) fn shore(seed: u32, p: DVec3, footprint: f64, h: f64, g: &Ground) -> f64 {
    let (rock, dune, _) = shore_forms(seed, p, footprint, h, g);
    rock + dune
}

/// The shore band's rock forms, its dune ridges, and the dune weight alone
/// (0..1) for a generator that lays its own dune field (300).
pub(super) fn shore_forms(seed: u32, p: DVec3, footprint: f64, h: f64, g: &Ground) -> (f64, f64, f64) {
    let near = 1.0 - smooth(3.0, 14.0, (h - SEA).abs());
    let back = smooth(SEA + 1.2, SEA + 3.5, h) * (1.0 - smooth(SEA + 9.0, SEA + 16.0, h));
    if near <= 0.0 && back <= 0.0 { return (0.0, 0.0, 0.0); }
    let f = |w: f64| filtered(w, footprint);
    let sandy = smooth(3.0, 14.0, g.sediment_m);
    let rocky = (1.0 - sandy) * (0.45 + 0.55 * g.hard() + smooth(0.08, 0.40, g.slope)).min(1.0);
    let (mut rock, mut dunes, mut dune_weight) = (0.0, 0.0, 0.0);
    if near > 0.0 && rocky > 0.0 {
        // Stacks and skerries lift the shallows; coves let the sea in.
        let stack = ridge(seed, p, 34.0, 295_031, 4) * 5.5 * f(34.0)
            + ridge(seed, p, 13.0, 295_037, 4) * 2.5 * f(13.0);
        let cove = smooth(0.60, 0.85, noise(seed, p / 47.0, 295_041)) * 3.0 * f(47.0);
        rock = (stack - cove) * rocky * near;
    }
    if back > 0.0 && sandy > 0.0 {
        let dune = ridge(seed, p, 27.0, 295_043, 2) * 3.2 * f(27.0)
            + ridge(seed, p, 11.0, 295_047, 2) * 0.8 * f(11.0);
        dune_weight = back * sandy * (1.0 - 0.6 * g.wet.clamp(0.0, 1.0));
        dunes = dune * dune_weight;
    }
    (rock, dunes, dune_weight)
}

/// Relief statistics over a square of generated columns (read-only probe).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TerrainProbe {
    pub samples: u32,
    /// Share of columns whose slope is at least 0.7 m/m.
    pub riser_fraction: f64,
    /// Share of columns lower than both neighbours on an axis by at least 0.5 m.
    pub drainage_density: f64,
    /// Distinct surface blocks on riser columns.
    pub exposed_bed_variety: u32,
    pub median_slope: f64,
    /// Share of riser columns whose surface block matches the higher axis
    /// neighbour's, so the face shows one bed instead of cutting across beds
    /// (gate 737 bed-contact benches raise it). 0 when there are no risers.
    pub single_bed_risers: f64,
    /// Mean number of block runs down each riser face (the higher neighbour's
    /// column between its top and this column's top, at most 48 voxels), so
    /// thin interbeds (gate 740) that repeat an adjacent rock still register.
    /// 0 when there are no risers.
    pub face_bands: f64,
    /// Interior columns standing 25-90 m above the sea (gate 737 low-hill ramp).
    pub low_hill_samples: u32,
    /// Share of those columns whose slope is above 1 m/m.
    pub low_hill_riser_fraction: f64,
    /// Distinct surface blocks on those columns with slope above 1 m/m.
    pub low_hill_bed_variety: u32,
    /// Columns standing 90 m or more above the sea, and an FNV digest of
    /// their position, height and surface block: equal digests mean the
    /// higher ground is unchanged between two generators.
    pub high_columns: u32,
    pub high_digest: u64,
    /// Share of bench contact snaps made while sampling whose bed under the
    /// tread is harder than the bed above it (resistant cap). The
    /// `--tilted-cap-snap` preference raises it. 0 when no contact snapped.
    pub resistant_cap_benches: f64,
    /// Bench samples taken while probing whose edge was stepped by a strike
    /// joint (`--tilted-joints`, gate 740 only). 0 with the switch off.
    pub joint_stepped_benches: u32,
    /// Share of sampled columns whose bench took a resistant outcrop rib
    /// (`--tilted-outcrop-ribs`, gate 740 only). 0 with the switch off.
    pub rib_column_share: f64,
    /// Cover samples on scarps cutting across tilted beds, and the share of
    /// them left bare rock (`--tilted-scarp-exposure`, gate 740). 0 when off.
    pub scarp_samples: u32,
    pub scarp_bare_fraction: f64,
    /// Rock lookups made while probing that landed in a seeded marker bed
    /// (`--tilted-marker-beds`, gate 740 only). 0 with the switch off.
    pub marker_bed_hits: u32,
    /// Bench samples lowered by a fault crush-zone recess while probing
    /// (`--tilted-fault-recess`, gate 740 only). 0 with the switch off.
    pub fault_recess_samples: u32,
    /// Share of gate 737 low-hill drainage bench samples stepped into a 1-3 m
    /// riser at a hard-over-soft bed contact (`--tilted-contact-knickpoints`).
    /// 0 with the switch off.
    pub contact_riser_share: f64,
    /// Gate 737 low-hill drainage bench samples checked for a knickpoint, and
    /// how many were stepped (`--tilted-contact-knickpoints`). 0 when off.
    pub contact_bench_samples: u32,
    pub contact_riser_samples: u32,
    /// Bench samples lowered by a soft-bed recess while probing
    /// (`--tilted-soft-recess`, gate 740 only). 0 with the switch off.
    pub soft_recess_samples: u32,
    /// Columns lowered by the gate 737 channel bed incision while probing,
    /// and their mean cut in metres (`--channel-bed-incision`). 0 when off.
    pub bed_incision_samples: u32,
    pub bed_incision_mean_m: f64,
    /// Incised columns whose cut reached the bare-rock floor (0.8 m+).
    pub bed_incision_bare_samples: u32,
    /// Incised columns inside the steep 0.5-1.5 m bank wall (riser band).
    pub bed_incision_wall_samples: u32,
    /// Lowest and highest interior column above the sea, metres (0 when empty).
    pub above_sea_min_m: f64,
    pub above_sea_max_m: f64,
    /// Share of sampled columns whose bench took a gate 740 interbed ledge
    /// lift or cut. 0 on older generators.
    pub ledge_column_share: f64,
    /// Interior columns standing 75-120 m above the sea (the foothill band
    /// `--tilted-foothill-bridge` targets), the share of them with slope at
    /// least 0.7 m/m, and distinct surface blocks on those risers.
    pub foothill_samples: u32,
    pub foothill_riser_fraction: f64,
    pub foothill_bed_variety: u32,
    /// Share of sampled columns that reached the gate 740 interbed tread test
    /// (fine, shown, slope tan >= 0.35), snapped or not. 0 on older generators.
    pub interbed_ledge_reach: f64,
    /// Population variance of interior column slopes, (m/m)^2: local slope
    /// variance, which `--fine-relief-micro-ledges` raises on steep hard rock.
    pub slope_variance: f64,
    /// Flank asymmetry: mean of |skewness| of the x and z neighbour height
    /// steps over the grid (dimensionless). Ridges with a gentle slab on one
    /// flank and a steep scarp on the other (`--tilted-thrust-asymmetry`)
    /// raise it; symmetric ridges sit near 0. 0 when the grid is flat.
    pub slope_skew: f64,
    /// Share of x/z neighbour height steps whose rise is 1-3 m: the density of
    /// bed-scale micro-steps, which `--tilted-fine-steps` raises on bare rock.
    pub micro_step_density: f64,
    /// Dip-joint notch gate tally over the probed benches
    /// (`tilted_dip_joints`, gate 736+). Zero `in_band` with the switch off.
    pub dip_notch: super::tilted::NotchTally,
}

/// Deterministic low-hill pose near (`cx`, `cz`) for the relief probe: the
/// centre, then square rings 1..=32 at 256 m stride (z then x ascending).
/// A pose hits when it and four points 96 m away, sampled at generator 736,
/// all stand 30-80 m above the sea with at least 20 m between them. No RNG,
/// no clock, and never dependent on gate 737. `None` when nothing hits.
pub fn low_hill_pose(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32) -> Option<(i32, i32)> {
    let base = crate::WorldSampleConfig { generator_version: 736, ..cfg.clone() };
    let vm = f64::from(base.voxel_meters()).max(0.01);
    let stride = ((256.0 / vm).round() as i32).max(1);
    let arm = ((96.0 / vm).round() as i32).max(1);
    let sea = f64::from(base.world_y(base.water_level()));
    let hits = |x: i32, z: i32| {
        let (mut lo, mut hi) = (f64::MAX, f64::MIN);
        for (dx, dz) in [(0, 0), (-arm, 0), (arm, 0), (0, -arm), (0, arm)] {
            let col = crate::sample_column_uncached(&base, x.saturating_add(dx), z.saturating_add(dz));
            let above = f64::from(col.height) * vm - sea;
            if !(30.0..=80.0).contains(&above) { return false; }
            lo = lo.min(above);
            hi = hi.max(above);
        }
        hi - lo >= 20.0
    };
    if hits(cx, cz) { return Some((cx, cz)); }
    for ring in 1..=32i32 {
        for j in -ring..=ring {
            for i in -ring..=ring {
                if i.abs() != ring && j.abs() != ring { continue; }
                let (x, z) = (cx.saturating_add(i * stride), cz.saturating_add(j * stride));
                if hits(x, z) { return Some((x, z)); }
            }
        }
    }
    None
}

/// Block runs down the face of column `up` from its top to just above
/// `floor` (voxel heights), capped at 48 voxels.
fn face_runs(cfg: &crate::WorldSampleConfig, x: i32, z: i32, up: crate::ColumnSample, floor: i32) -> u32 {
    let top = up.height;
    let bottom = floor.max(top - 48) + 1;
    let mut runs = 0u32;
    let mut last = None;
    for y in (bottom..=top).rev() {
        let block = crate::sample_block_in_column(cfg, glam::IVec3::new(x, y, z), up);
        if last != Some(block) { runs += 1; last = Some(block); }
    }
    runs
}

/// Samples generated column heights on a `step`-voxel grid within `radius`
/// voxels of (`cx`, `cz`). Pure: reads only the column generator.
pub fn terrain_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> TerrainProbe {
    terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column)
}

/// Same-grid outcrop-rib A/B: the probe with `--tilted-outcrop-ribs` forced
/// off, then on, on this thread only, sampling uncached columns so the shared
/// column cache never mixes the two. `None` below gate 740 (ribs never apply).
pub fn rib_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !engine_voxel::uses_thin_interbeds(cfg.generator_version) { return None; }
    let off = super::tilted::with_outcrop_ribs(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_outcrop_ribs(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid interbed-ledge A/B: the gate-740 cut-and-fill ledge forced off,
/// then left on, on this thread only, sampling uncached columns. `None` below
/// gate 740 (no thin interbeds). Isolates the ledge's riser delta.
pub fn interbed_ledge_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !engine_voxel::uses_thin_interbeds(cfg.generator_version) { return None; }
    let off = super::tilted::with_interbed_ledges(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_interbed_ledges(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid fault-rotation A/B: the probe with `--tilted-fault-rotation`
/// forced off, then on, on this thread only, sampling uncached columns.
/// When the grid at (`cx`,`cz`) is unchanged it re-centres on the first column
/// (16 rings, 512 m apart) the rotation changes and returns that centre.
/// `None` below gate 740 (no fault blocks to rotate).
pub fn rotation_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, (i32, i32))> {
    if !engine_voxel::uses_thin_interbeds(cfg.generator_version) { return None; }
    let run = |x: i32, z: i32| {
        let off = super::tilted::with_fault_rotation(false, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        let on = super::tilted::with_fault_rotation(true, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        (off, on)
    };
    let (off, on) = run(cx, cz);
    if off != on { return Some((off, on, (cx, cz))); }
    let differs = |x: i32, z: i32| {
        let a = super::tilted::with_fault_rotation(false, || crate::sample_column_uncached(cfg, x, z));
        let b = super::tilted::with_fault_rotation(true, || crate::sample_column_uncached(cfg, x, z));
        a.height != b.height || a.surface != b.surface || a.filler != b.filler
    };
    let vm = f64::from(cfg.voxel_meters()).max(0.01);
    let stride = ((512.0 / vm).round() as i32).max(1);
    for ring in 1..=16i32 {
        for j in -ring..=ring {
            for i in -ring..=ring {
                if i.abs() != ring && j.abs() != ring { continue; }
                let (x, z) = (cx.saturating_add(i * stride), cz.saturating_add(j * stride));
                if differs(x, z) {
                    let (off, on) = run(x, z);
                    return Some((off, on, (x, z)));
                }
            }
        }
    }
    Some((off, on, (cx, cz)))
}

/// Same-grid low-hill ledge A/B: the probe with `--tilted-low-hill-ledges`
/// forced off, then on, on this thread only, sampling uncached columns.
/// `None` below gate 737 (no low-hill ramp for the ledges to tighten). When
/// off and on match at (`cx`, `cz`) the probe re-centres on the first column
/// of square rings 1..=16 at 512 m stride whose height or rock the switch
/// changes (a 25-90 m tilted hillside). Returns the centre used.
pub fn ledges_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, (i32, i32))> {
    if !super::tilted::low_ramp_active(cfg.generator_version) { return None; }
    let run = |x: i32, z: i32| {
        let off = super::tilted::with_low_hill_ledges(false, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        let on = super::tilted::with_low_hill_ledges(true, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        (off, on)
    };
    let (off, on) = run(cx, cz);
    if off != on { return Some((off, on, (cx, cz))); }
    let differs = |x: i32, z: i32| {
        let a = super::tilted::with_low_hill_ledges(false, || crate::sample_column_uncached(cfg, x, z));
        let b = super::tilted::with_low_hill_ledges(true, || crate::sample_column_uncached(cfg, x, z));
        a.height != b.height || a.surface != b.surface || a.filler != b.filler
    };
    let vm = f64::from(cfg.voxel_meters()).max(0.01);
    let stride = ((512.0 / vm).round() as i32).max(1);
    for ring in 1..=16i32 {
        for j in -ring..=ring {
            for i in -ring..=ring {
                if i.abs() != ring && j.abs() != ring { continue; }
                let (x, z) = (cx.saturating_add(i * stride), cz.saturating_add(j * stride));
                if differs(x, z) {
                    let (off, on) = run(x, z);
                    return Some((off, on, (x, z)));
                }
            }
        }
    }
    Some((off, on, (cx, cz)))
}

/// Same-grid strike-joint A/B: the probe with `--tilted-joints` forced off,
/// then on, on this thread only, sampling uncached columns. `None` below gate
/// 740 (no dip direction, so benches never step).
pub fn joints_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !engine_voxel::uses_thin_interbeds(cfg.generator_version) { return None; }
    let off = super::tilted::with_tilted_joints(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_tilted_joints(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid fault-aligned bench A/B: the probe with `--tilted-fault-bench`
/// forced off, then on, on this thread only, sampling uncached columns.
/// `None` below gate 740 (no fault throw or crush bands).
pub fn fault_bench_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !engine_voxel::uses_thin_interbeds(cfg.generator_version) { return None; }
    let off = super::tilted::with_fault_bench(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_fault_bench(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid fault recess A/B: the probe with `--tilted-fault-recess` forced
/// off, then on, on this thread only, sampling uncached columns. `None` below
/// gate 740 (no fault planes).
pub fn fault_recess_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !engine_voxel::uses_thin_interbeds(cfg.generator_version) { return None; }
    let off = super::tilted::with_fault_recess(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_fault_recess(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid soft-bed recess A/B: the probe with `--tilted-soft-recess` forced
/// off, then on, on this thread only, sampling uncached columns. `None` below
/// gate 740 (recesses never apply). Recesses only cut weak beds on fine belt
/// hillsides, so when off and on match at (`cx`, `cz`) the probe re-centres on
/// the first column of square rings 1..=16 at 512 m stride (z then x
/// ascending) whose height or rock the switch changes. Returns the centre
/// used. No RNG, no clock.
pub fn soft_recess_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, (i32, i32))> {
    if !engine_voxel::uses_thin_interbeds(cfg.generator_version) { return None; }
    let run = |x: i32, z: i32| {
        let off = super::tilted::with_soft_recess(false, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        let on = super::tilted::with_soft_recess(true, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        (off, on)
    };
    let (off, on) = run(cx, cz);
    if off != on { return Some((off, on, (cx, cz))); }
    let differs = |x: i32, z: i32| {
        let a = super::tilted::with_soft_recess(false, || crate::sample_column_uncached(cfg, x, z));
        let b = super::tilted::with_soft_recess(true, || crate::sample_column_uncached(cfg, x, z));
        a.height != b.height || a.surface != b.surface || a.filler != b.filler
    };
    let vm = f64::from(cfg.voxel_meters()).max(0.01);
    let stride = ((512.0 / vm).round() as i32).max(1);
    for ring in 1..=16i32 {
        for j in -ring..=ring {
            for i in -ring..=ring {
                if i.abs() != ring && j.abs() != ring { continue; }
                let (x, z) = (cx.saturating_add(i * stride), cz.saturating_add(j * stride));
                if differs(x, z) {
                    let (off, on) = run(x, z);
                    return Some((off, on, (x, z)));
                }
            }
        }
    }
    Some((off, on, (cx, cz)))
}

/// Same-grid scarp-notch A/B: the probe with `--tilted-scarp-notches` forced
/// off, then on, on this thread only, sampling uncached columns, plus the
/// samples that took a notch. `None` below gate 737 (notches never apply).
pub fn scarp_notches_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, u32)> {
    if !engine_voxel::uses_buried_history(cfg.generator_version) { return None; }
    let off = super::tilted::with_scarp_notches(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    super::tilted::scarp_notch_count_begin();
    let on = super::tilted::with_scarp_notches(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let notched = super::tilted::scarp_notch_count_end();
    Some((off, on, notched))
}

/// Same-grid bed-contrast notch A/B: scarp notches forced on in both runs,
/// `--scarp-contrast-notches` forced off, then on, on this thread only,
/// sampling uncached columns, plus the notched samples of the on run. `None`
/// below gate 737 (notches never apply). The last value tallies the on run's
/// contrast-weighted notches: [deepened, shallowed, unchanged, unsampled].
#[allow(clippy::type_complexity)]
pub fn scarp_contrast_notches_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, u32, [u32; 4])> {
    if !engine_voxel::uses_buried_history(cfg.generator_version) { return None; }
    let probe = || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached);
    let off = super::tilted::with_scarp_notches(true, || super::tilted::with_scarp_contrast(false, probe));
    super::tilted::scarp_notch_count_begin();
    super::tilted::scarp_contrast_count_begin();
    let on = super::tilted::with_scarp_notches(true, || super::tilted::with_scarp_contrast(true, probe));
    let tally = super::tilted::scarp_contrast_count_end();
    let notched = super::tilted::scarp_notch_count_end();
    Some((off, on, notched, tally))
}

/// Same-grid scarp/dip asymmetry A/B: the probe with `--tilted-scarp-asymmetry`
/// forced off, then on, on this thread only, sampling uncached columns, plus
/// the (scarp-facing, dip-facing) bench samples the switch scaled. `None`
/// below gate 736 (no tilted benches).
pub fn scarp_asymmetry_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, (u32, u32))> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_scarp_asymmetry(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    super::tilted::scarp_asym_count_begin();
    let on = super::tilted::with_scarp_asymmetry(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let counts = super::tilted::scarp_asym_count_end();
    Some((off, on, counts))
}

/// Same-grid fold plunge A/B: the probe with `--tilted-fold-plunge` forced
/// off, then on, on this thread only, sampling uncached columns. `None` below
/// gate 736 (no tilted strata).
pub fn fold_plunge_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_fold_plunge(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_fold_plunge(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid harmonic bed-thickness A/B: the probe with
/// `--tilted-bed-thickness-warp` forced off, then on, on this thread only,
/// sampling uncached columns. `None` below gate 736 (no tilted strata).
pub fn bed_thickness_warp_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_bed_thickness_warp(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_bed_thickness_warp(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid thrust asymmetry A/B: the probe with `--tilted-thrust-asymmetry`
/// forced off, then on, on this thread only, sampling uncached columns.
/// `None` below gate 736 (no tilted strata).
pub fn thrust_asymmetry_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_thrust_asymmetry(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_thrust_asymmetry(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid ramp-flat A/B: the probe with `--tilted-ramp-flat` forced off,
/// then on, on this thread only, sampling uncached columns. `None` below
/// gate 736 (no tilted strata).
pub fn ramp_flat_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_ramp_flat(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_ramp_flat(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid pop-up wedge A/B: the probe with `--tilted-pop-up-wedge` forced
/// off, then on, on this thread only, sampling uncached columns. `None` below
/// gate 736 (no tilted strata). The fold only reaches columns inside a
/// mountain belt, so when off and on match at (`cx`, `cz`) the probe
/// re-centres on the first column of square rings 1..=16 at 512 m stride
/// (z then x ascending) whose height or rock the switch changes. Returns the
/// centre used. No RNG, no clock.
pub fn pop_up_wedge_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, (i32, i32))> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let run = |x: i32, z: i32| {
        let off = super::tilted::with_pop_up_wedge(false, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        let on = super::tilted::with_pop_up_wedge(true, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        (off, on)
    };
    let (off, on) = run(cx, cz);
    if off != on { return Some((off, on, (cx, cz))); }
    let differs = |x: i32, z: i32| {
        let a = super::tilted::with_pop_up_wedge(false, || crate::sample_column_uncached(cfg, x, z));
        let b = super::tilted::with_pop_up_wedge(true, || crate::sample_column_uncached(cfg, x, z));
        a.height != b.height || a.surface != b.surface || a.filler != b.filler
    };
    let vm = f64::from(cfg.voxel_meters()).max(0.01);
    let stride = ((512.0 / vm).round() as i32).max(1);
    for ring in 1..=16i32 {
        for j in -ring..=ring {
            for i in -ring..=ring {
                if i.abs() != ring && j.abs() != ring { continue; }
                let (x, z) = (cx.saturating_add(i * stride), cz.saturating_add(j * stride));
                if differs(x, z) {
                    let (off, on) = run(x, z);
                    return Some((off, on, (x, z)));
                }
            }
        }
    }
    Some((off, on, (cx, cz)))
}

/// Same-grid crestal graben A/B: the probe with `--tilted-crestal-grabens`
/// forced off, then on, on this thread only, sampling uncached columns.
/// `None` below gate 736 (no tilted strata). Grabens only reach fold crests
/// inside a mountain belt, so when off and on match at (`cx`, `cz`) the probe
/// re-centres on the first column of square rings 1..=16 at 512 m stride
/// (z then x ascending) whose height or rock the switch changes. Returns the
/// centre used. No RNG, no clock.
pub fn crestal_grabens_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, (i32, i32))> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let run = |x: i32, z: i32| {
        let off = super::tilted::with_crestal_grabens(false, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        let on = super::tilted::with_crestal_grabens(true, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        (off, on)
    };
    let (off, on) = run(cx, cz);
    if off != on { return Some((off, on, (cx, cz))); }
    let differs = |x: i32, z: i32| {
        let a = super::tilted::with_crestal_grabens(false, || crate::sample_column_uncached(cfg, x, z));
        let b = super::tilted::with_crestal_grabens(true, || crate::sample_column_uncached(cfg, x, z));
        a.height != b.height || a.surface != b.surface || a.filler != b.filler
    };
    let vm = f64::from(cfg.voxel_meters()).max(0.01);
    let stride = ((512.0 / vm).round() as i32).max(1);
    for ring in 1..=16i32 {
        for j in -ring..=ring {
            for i in -ring..=ring {
                if i.abs() != ring && j.abs() != ring { continue; }
                let (x, z) = (cx.saturating_add(i * stride), cz.saturating_add(j * stride));
                if differs(x, z) {
                    let (off, on) = run(x, z);
                    return Some((off, on, (x, z)));
                }
            }
        }
    }
    Some((off, on, (cx, cz)))
}

/// Same-grid duplex horse A/B: the probe with `--tilted-duplex-horses`
/// forced off, then on, on this thread only, sampling uncached columns.
/// `None` below gate 736 (no tilted strata).
pub fn duplex_horses_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_duplex_horses(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_duplex_horses(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid monocline drape A/B: the probe with `--tilted-monocline-flexure`
/// forced off, then on, on this thread only, sampling uncached columns.
/// `None` below gate 736 (no tilted strata).
pub fn monocline_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_monocline_flexure(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_monocline_flexure(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid backthrust step A/B: the probe with `--tilted-backthrust-steps`
/// forced off, then on, on this thread only, sampling uncached columns.
/// `None` below gate 736 (no tilted strata).
pub fn backthrust_steps_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_backthrust_steps(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_backthrust_steps(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid rollover fault A/B: the probe with `--tilted-rollover-faults`
/// forced off, then on, on this thread only, sampling uncached columns.
/// `None` below gate 736 (no tilted strata). When off and on match at
/// (`cx`, `cz`) it re-centres on the nearest ring point (512 m stride, up to
/// 16 rings) whose column the faults change. Returns the centre used.
pub fn rollover_faults_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, (i32, i32))> {
    use super::tilted::with_rollover_faults;
    if !super::tilted::active(cfg.generator_version) { return None; }
    let run = |x: i32, z: i32| {
        let off = with_rollover_faults(false, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        let on = with_rollover_faults(true, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        (off, on)
    };
    let (off, on) = run(cx, cz);
    if off != on { return Some((off, on, (cx, cz))); }
    let differs = |x: i32, z: i32| {
        let a = with_rollover_faults(false, || crate::sample_column_uncached(cfg, x, z));
        let b = with_rollover_faults(true, || crate::sample_column_uncached(cfg, x, z));
        a.height != b.height || a.surface != b.surface || a.filler != b.filler
    };
    let vm = f64::from(cfg.voxel_meters()).max(0.01);
    let stride = ((512.0 / vm).round() as i32).max(1);
    for ring in 1..=16i32 {
        for j in -ring..=ring {
            for i in -ring..=ring {
                if i.abs() != ring && j.abs() != ring { continue; }
                let (x, z) = (cx.saturating_add(i * stride), cz.saturating_add(j * stride));
                if differs(x, z) {
                    let (off, on) = run(x, z);
                    return Some((off, on, (x, z)));
                }
            }
        }
    }
    Some((off, on, (cx, cz)))
}

/// Same-grid thrust window A/B: the probe with `--tilted-thrust-window`
/// forced off, then on, on this thread only, sampling uncached columns.
/// Also returns the fold evaluations a window lowered by more than 1 m in the
/// on pass (0 means the grid missed every window) and the deepest drop a
/// window applied there, metres (bounded to 48).
/// `None` below gate 736 (no tilted strata).
pub fn thrust_window_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, u64, f64)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let (off, _, _) = super::tilted::with_thrust_window(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let (on, windowed, deepest) = super::tilted::with_thrust_window(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on, windowed, deepest))
}

/// Same-grid piercement dome A/B: the probe with `--tilted-piercement-domes`
/// forced off, then on, on this thread only, sampling uncached columns.
/// Also returns the fold evaluations a dome lifted by more than 1 m in the
/// on pass (0 means the grid missed every dome).
/// `None` below gate 736 (no tilted strata).
pub fn piercement_domes_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, u64)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_piercement_domes(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let (on, domed) = super::tilted::with_piercement_domes_tallied(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on, domed))
}

/// Same-grid triangle-zone A/B: the probe with `--tilted-triangle-zone`
/// forced off, then on, on this thread only, sampling uncached columns. Also
/// returns the fold evaluations a wedge moved by more than 1 m in the on pass.
/// `None` below gate 736 (no tilted strata).
pub fn triangle_zone_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, u64)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let (off, _) = super::tilted::with_triangle_zone_tallied(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let (on, wedged) = super::tilted::with_triangle_zone_tallied(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on, wedged))
}

/// Same-grid axial cleavage A/B: the probe with `--tilted-axial-cleavage`
/// forced off, then on, on this thread only, sampling uncached columns. Also
/// returns the hinge-band fold evaluations of each pass (the off pass never
/// evaluates the term, so it reads 0). `None` below gate 736. When off and
/// on match at (`cx`, `cz`) the probe re-centres like the chevron probe:
/// square rings 1..=16 at 512 m, then rings 1..=48 at 4096 m, taking the first
/// column inside the hinge band whose height or rock the switch changes.
/// Returns the centre used and the stage (0 centre, 1 near, 2 far, 3 none).
/// No RNG, no clock.
#[allow(clippy::type_complexity)]
pub fn axial_cleavage_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, u64, u64, (i32, i32), u8)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let run = |x: i32, z: i32| {
        let (off, off_band) = super::tilted::with_axial_cleavage(false, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        let (on, on_band) = super::tilted::with_axial_cleavage(true, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        (off, on, off_band, on_band)
    };
    let (off, on, off_band, on_band) = run(cx, cz);
    if off != on { return Some((off, on, off_band, on_band, (cx, cz), 0)); }
    let differs = |x: i32, z: i32| {
        let (a, _) = super::tilted::with_axial_cleavage(false, || crate::sample_column_uncached(cfg, x, z));
        let (b, band) = super::tilted::with_axial_cleavage(true, || crate::sample_column_uncached(cfg, x, z));
        band > 0 && (a.height != b.height || a.surface != b.surface || a.filler != b.filler)
    };
    let vm = f64::from(cfg.voxel_meters()).max(0.01);
    for (stage, stride_m, rings) in [(1u8, 512.0, 16i32), (2u8, CHEVRON_FAR_STRIDE_M, CHEVRON_FAR_RINGS)] {
        let stride = ((stride_m / vm).round() as i32).max(1);
        for ring in 1..=rings {
            for j in -ring..=ring {
                for i in -ring..=ring {
                    if i.abs() != ring && j.abs() != ring { continue; }
                    let (x, z) = (cx.saturating_add(i.saturating_mul(stride)), cz.saturating_add(j.saturating_mul(stride)));
                    if differs(x, z) {
                        let (off, on, off_band, on_band) = run(x, z);
                        return Some((off, on, off_band, on_band, (x, z), stage));
                    }
                }
            }
        }
    }
    Some((off, on, off_band, on_band, (cx, cz), 3))
}

/// Same-grid fault-propagation forelimb A/B: the probe with
/// `--tilted-fault-propagation-forelimb` forced off, then on, on this thread
/// only, sampling uncached columns. Also returns the fold evaluations the
/// forelimb term moved by more than 1 m in the on pass. `None` below gate 736.
/// When the grid at (`cx`, `cz`) misses every forelimb (no steepened
/// evaluation or identical passes) the probe re-centres like the axial
/// cleavage probe: square rings 1..=16 at 512 m, then the far rings, taking
/// the first column the switch steepens and changes. Returns the centre used
/// and the stage (0 centre, 1 near, 2 far, 3 none), plus the on pass's
/// forelimb term evaluations and peak |shift| in metres. No RNG, no clock.
#[allow(clippy::type_complexity)]
pub fn fault_propagation_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, u64, (i32, i32), u8, (u64, f64))> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let run = |x: i32, z: i32| {
        let (off, _) = super::tilted::with_fault_propagation_tallied(false, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        let (on, steepened, evals, peak) = super::tilted::with_fault_propagation_measured(true, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        (off, on, steepened, (evals, peak))
    };
    let (off, on, steepened, extent) = run(cx, cz);
    if steepened > 0 && off != on { return Some((off, on, steepened, (cx, cz), 0, extent)); }
    let differs = |x: i32, z: i32| {
        let (a, _) = super::tilted::with_fault_propagation_tallied(false, || crate::sample_column_uncached(cfg, x, z));
        let (b, hit) = super::tilted::with_fault_propagation_tallied(true, || crate::sample_column_uncached(cfg, x, z));
        hit > 0 && (a.height != b.height || a.surface != b.surface || a.filler != b.filler)
    };
    let vm = f64::from(cfg.voxel_meters()).max(0.01);
    for (stage, stride_m, rings) in [(1u8, 512.0, 16i32), (2u8, CHEVRON_FAR_STRIDE_M, CHEVRON_FAR_RINGS)] {
        let stride = ((stride_m / vm).round() as i32).max(1);
        for ring in 1..=rings {
            for j in -ring..=ring {
                for i in -ring..=ring {
                    if i.abs() != ring && j.abs() != ring { continue; }
                    let (x, z) = (cx.saturating_add(i.saturating_mul(stride)), cz.saturating_add(j.saturating_mul(stride)));
                    if differs(x, z) {
                        let (off, on, steepened, extent) = run(x, z);
                        return Some((off, on, steepened, (x, z), stage, extent));
                    }
                }
            }
        }
    }
    Some((off, on, steepened, (cx, cz), 3, extent))
}

/// Same-grid klippe outlier A/B: the probe with `--tilted-klippe-outliers`
/// forced off, then on, on this thread only, sampling uncached columns. Also
/// returns the fold evaluations an outlier lifted in the on pass (0 means the
/// grid missed every outlier). `None` below gate 736.
pub fn klippe_outliers_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, u64)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let (off, _) = super::tilted::with_klippe_outliers_tallied(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let (on, lifted) = super::tilted::with_klippe_outliers_tallied(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on, lifted))
}

/// Same-grid perched-syncline A/B: the probe with `--tilted-perched-synclines`
/// forced off, then on, on this thread only, sampling uncached columns. Also
/// returns the fold evaluations moved by more than 1 m in the on pass and the
/// peak keel lift / crest erosion in metres (both >= 0) of the on pass.
/// `None` below gate 736.
pub fn perched_synclines_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, u64, (f64, f64))> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let (off, _) = super::tilted::with_perched_synclines_tallied(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let ((on, moved), extent) = super::tilted::with_perched_synclines_extent(|| {
        super::tilted::with_perched_synclines_tallied(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached))
    });
    Some((off, on, moved, extent))
}

/// Same-grid flower-structure A/B: the probe with `--tilted-flower-structures`
/// forced off, then on, on this thread only, sampling uncached columns. Also
/// returns the fold evaluations lifted by more than 1 m and the peak |lift|
/// in metres of the on pass. `None` below gate 736.
pub fn flower_structures_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, u64, f64)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let (off, _, _) = super::tilted::with_flower_structures_tallied(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let (on, lifted, peak) = super::tilted::with_flower_structures_tallied(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on, lifted, peak))
}

/// Aggregate of the flower-structure A/B over a fixed site sweep.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FlowerSweep {
    /// Sites probed.
    pub sites: u32,
    /// Sites whose on pass lifted at least one fold evaluation by > 1 m.
    pub sites_hit: u32,
    /// Hit sites whose riser fraction rose / exposed bed variety rose.
    pub riser_up: u32,
    pub bed_up: u32,
    /// Mean riser-fraction and bed-variety deltas over hit sites (0 if none).
    pub mean_riser_delta_hit: f64,
    pub mean_bed_delta_hit: f64,
    /// Peak |lift| over all sites, metres.
    pub peak_lift_m: f64,
}

/// Site offsets of the flower sweep, metres from the probe centre. Eight
/// sites 150 m apart on both axes cover more than one 420 m zone spacing in
/// any strike direction, so a single small probe square missing every
/// 56 m wide arch no longer hides the riser / bed deltas.
const FLOWER_SWEEP_OFFSETS_M: [(i32, i32); 8] = [
    (0, 0), (150, 0), (300, 0), (450, 0), (0, 150), (0, 300), (0, 450), (225, 225),
];

/// Same-grid flower-structure A/B repeated over [`FLOWER_SWEEP_OFFSETS_M`]
/// (scaled to voxels by `voxel_m`), aggregating deltas over the sites the
/// arches actually reached. `None` below gate 736.
pub fn flower_structures_sweep(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32, voxel_m: f64) -> Option<FlowerSweep> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let vm = if voxel_m.is_finite() && voxel_m > 0.01 { voxel_m } else { 1.0 };
    let mut out = FlowerSweep::default();
    let (mut riser_sum, mut bed_sum) = (0.0, 0.0);
    for &(dx, dz) in FLOWER_SWEEP_OFFSETS_M.iter() {
        let sx = cx.saturating_add((f64::from(dx) / vm).round() as i32);
        let sz = cz.saturating_add((f64::from(dz) / vm).round() as i32);
        let Some((off, on, lifted, peak)) = flower_structures_ab_probe(cfg, sx, sz, radius, step) else { return None };
        out.sites += 1;
        out.peak_lift_m = out.peak_lift_m.max(peak);
        if lifted == 0 { continue; }
        out.sites_hit += 1;
        let dr = on.riser_fraction - off.riser_fraction;
        let db = f64::from(on.exposed_bed_variety) - f64::from(off.exposed_bed_variety);
        if dr > 0.0 { out.riser_up += 1; }
        if db > 0.0 { out.bed_up += 1; }
        riser_sum += dr;
        bed_sum += db;
    }
    if out.sites_hit > 0 {
        out.mean_riser_delta_hit = riser_sum / f64::from(out.sites_hit);
        out.mean_bed_delta_hit = bed_sum / f64::from(out.sites_hit);
    }
    Some(out)
}

/// Same-grid flatiron facet A/B: the probe with the `tilted_flatiron_facets`
/// system forced off, then on, on this thread only, sampling uncached columns.
/// `None` below gate 736 (no tilted strata).
pub fn flatiron_facets_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_flatiron_facets(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_flatiron_facets(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid fold-level flatiron facet A/B: the probe with
/// `--tilted-flatiron-fold-facets` forced off, then on, on this thread only,
/// sampling uncached columns. `None` below gate 736 (no tilted strata).
pub fn flatiron_fold_facets_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_flatiron_fold_facets(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_flatiron_fold_facets(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid breached-anticline A/B: the probe with
/// `--tilted-breached-anticline` forced off, then on, on this thread only,
/// sampling uncached columns, plus the count of fold evaluations breached by
/// more than 1 m in the on pass. `None` below gate 736 (no tilted strata).
pub fn breached_anticline_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, u64)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let (off, _) = super::tilted::with_breached_anticline(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let (on, breached) = super::tilted::with_breached_anticline(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on, breached))
}

/// Same-grid parasitic limb-fold A/B: the probe with `--tilted-parasitic-folds`
/// forced off, then on, on this thread only, sampling uncached columns, plus
/// the count of fold evaluations moved by more than 2 m in the on pass.
/// `None` below gate 736 (no tilted strata).
pub fn parasitic_folds_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, u64)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let (off, _) = super::tilted::with_parasitic_folds(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let (on, moved) = super::tilted::with_parasitic_folds(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on, moved))
}

/// Same-grid relay ramp A/B: the probe with `--tilted-relay-ramp` forced off,
/// then on, on this thread only, sampling uncached columns. `None` below
/// gate 736 (no tilted strata).
pub fn relay_ramp_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_relay_ramp(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_relay_ramp(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid unconformity cap A/B: the probe with `--tilted-unconformity-cap`
/// forced off, then on, on this thread only, sampling uncached columns. The
/// third value is the share of capped fold evaluations of the on pass that
/// fell inside the 18 m contact band (0 when none were capped). `None` below
/// gate 736 (no tilted strata).
pub fn unconformity_cap_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, f64)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_unconformity_cap(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    super::tilted::take_unconformity_tally();
    let on = super::tilted::with_unconformity_cap(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let (n, k) = super::tilted::take_unconformity_tally();
    let share = if n == 0 { 0.0 } else { k as f64 / n as f64 };
    Some((off, on, share))
}

/// Same-grid en-echelon fold A/B: the probe with `--tilted-en-echelon-folds`
/// forced off, then on, on this thread only, sampling uncached columns. The
/// third value is the share of pod evaluations of the on pass inside a pod
/// crest core (0 when none ran). `None` below gate 736 (no tilted strata).
pub fn en_echelon_folds_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, f64)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_en_echelon_folds(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    super::tilted::take_en_echelon_tally();
    let on = super::tilted::with_en_echelon_folds(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let (n, k) = super::tilted::take_en_echelon_tally();
    let share = if n == 0 { 0.0 } else { k as f64 / n as f64 };
    Some((off, on, share))
}

/// Same-grid inverted buttress A/B: the probe with `--tilted-inverted-buttress`
/// forced off, then on, on this thread only, sampling uncached columns. The
/// third value is the share of lifted evaluations of the on pass that sit on
/// the steep footwall riser (0 when none lifted). `None` below gate 736.
pub fn inverted_buttress_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, f64)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_inverted_buttress(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    super::tilted::take_inverted_buttress_tally();
    let on = super::tilted::with_inverted_buttress(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let (n, k) = super::tilted::take_inverted_buttress_tally();
    let share = if n == 0 { 0.0 } else { k as f64 / n as f64 };
    Some((off, on, share))
}

/// Same-grid chevron hinge A/B: the probe with `--tilted-chevron-hinges`
/// forced off, then on, on this thread only, sampling uncached columns.
/// `None` below gate 736 (no tilted strata). The fold only reaches columns
/// inside a mountain belt, so when off and on match at (`cx`, `cz`) the probe
/// re-centres on the first column of square rings 1..=16 at 512 m stride
/// (z then x ascending) whose height or rock the switch changes. Returns the
/// centre used. If none differs, stage 2 searches rings 1..=48 at 4096 m
/// stride, skipping columns where `fold` never took the chevron branch.
/// Also returns the fold hits of the final on pass and the search stage
/// (0 centre, 1 near rings, 2 far rings, 3 none found). No RNG, no clock.
pub fn chevron_hinges_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, (i32, i32), u64, u8)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let run = |x: i32, z: i32| {
        let off = super::tilted::with_chevron_hinges(false, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        super::tilted::take_chevron_fold_tally();
        let on = super::tilted::with_chevron_hinges(true, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        let hits = super::tilted::take_chevron_fold_tally();
        (off, on, hits)
    };
    let (off, on, hits) = run(cx, cz);
    if off != on { return Some((off, on, (cx, cz), hits, 0)); }
    let differs = |x: i32, z: i32| {
        let a = super::tilted::with_chevron_hinges(false, || crate::sample_column_uncached(cfg, x, z));
        let b = super::tilted::with_chevron_hinges(true, || crate::sample_column_uncached(cfg, x, z));
        a.height != b.height || a.surface != b.surface || a.filler != b.filler
    };
    let vm = f64::from(cfg.voxel_meters()).max(0.01);
    let stride = ((512.0 / vm).round() as i32).max(1);
    for ring in 1..=16i32 {
        for j in -ring..=ring {
            for i in -ring..=ring {
                if i.abs() != ring && j.abs() != ring { continue; }
                let (x, z) = (cx.saturating_add(i * stride), cz.saturating_add(j * stride));
                if differs(x, z) {
                    let (off, on, hits) = run(x, z);
                    return Some((off, on, (x, z), hits, 1));
                }
            }
        }
    }
    let far = ((CHEVRON_FAR_STRIDE_M / vm).round() as i32).max(1);
    for ring in 1..=CHEVRON_FAR_RINGS {
        for j in -ring..=ring {
            for i in -ring..=ring {
                if i.abs() != ring && j.abs() != ring { continue; }
                let (x, z) = (cx.saturating_add(i.saturating_mul(far)), cz.saturating_add(j.saturating_mul(far)));
                super::tilted::take_chevron_fold_tally();
                let _ = super::tilted::with_chevron_hinges(true, || crate::sample_column_uncached(cfg, x, z));
                if super::tilted::take_chevron_fold_tally() == 0 { continue; }
                if differs(x, z) {
                    let (off, on, hits) = run(x, z);
                    return Some((off, on, (x, z), hits, 2));
                }
            }
        }
    }
    Some((off, on, (cx, cz), 0, 3))
}

/// Far belt search stride for the chevron A/B probe (metres).
const CHEVRON_FAR_STRIDE_M: f64 = 4096.0;
/// Far belt search ring count (48 x 4096 m, about 197 km).
const CHEVRON_FAR_RINGS: i32 = 48;

/// Same-grid tear-fault A/B: the probe with `--tilted-tear-faults` forced off,
/// then on, on this thread only, sampling uncached columns. `None` below gate
/// 736. When off and on match at (`cx`, `cz`) the probe re-centres on the
/// first column of square rings 1..=16 at 512 m stride (z then x ascending)
/// whose height or rock the switch changes. Returns the centre used.
pub fn tear_faults_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, (i32, i32))> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let run = |x: i32, z: i32| {
        let off = super::tilted::with_tear_faults(false, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        let on = super::tilted::with_tear_faults(true, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        (off, on)
    };
    let (off, on) = run(cx, cz);
    if off != on { return Some((off, on, (cx, cz))); }
    let differs = |x: i32, z: i32| {
        let a = super::tilted::with_tear_faults(false, || crate::sample_column_uncached(cfg, x, z));
        let b = super::tilted::with_tear_faults(true, || crate::sample_column_uncached(cfg, x, z));
        a.height != b.height || a.surface != b.surface || a.filler != b.filler
    };
    let vm = f64::from(cfg.voxel_meters()).max(0.01);
    let stride = ((512.0 / vm).round() as i32).max(1);
    for ring in 1..=16i32 {
        for j in -ring..=ring {
            for i in -ring..=ring {
                if i.abs() != ring && j.abs() != ring { continue; }
                let (x, z) = (cx.saturating_add(i * stride), cz.saturating_add(j * stride));
                if differs(x, z) {
                    let (off, on) = run(x, z);
                    return Some((off, on, (x, z)));
                }
            }
        }
    }
    Some((off, on, (cx, cz)))
}

/// Same-grid kink-band A/B: the probe with `--tilted-kink-bands` forced off,
/// then on, on this thread only, sampling uncached columns. `None` below gate
/// 736. When off and on match at (`cx`, `cz`) the probe re-centres on the
/// first column of square rings 1..=16 at 512 m stride (z then x ascending)
/// whose height or rock the switch changes. Returns the centre used.
pub fn kink_bands_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, (i32, i32))> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let run = |x: i32, z: i32| {
        let off = super::tilted::with_kink_bands(false, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        let on = super::tilted::with_kink_bands(true, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        (off, on)
    };
    let (off, on) = run(cx, cz);
    if off != on { return Some((off, on, (cx, cz))); }
    let differs = |x: i32, z: i32| {
        let a = super::tilted::with_kink_bands(false, || crate::sample_column_uncached(cfg, x, z));
        let b = super::tilted::with_kink_bands(true, || crate::sample_column_uncached(cfg, x, z));
        a.height != b.height || a.surface != b.surface || a.filler != b.filler
    };
    let vm = f64::from(cfg.voxel_meters()).max(0.01);
    let stride = ((512.0 / vm).round() as i32).max(1);
    for ring in 1..=16i32 {
        for j in -ring..=ring {
            for i in -ring..=ring {
                if i.abs() != ring && j.abs() != ring { continue; }
                let (x, z) = (cx.saturating_add(i * stride), cz.saturating_add(j * stride));
                if differs(x, z) {
                    let (off, on) = run(x, z);
                    return Some((off, on, (x, z)));
                }
            }
        }
    }
    Some((off, on, (cx, cz)))
}

/// Same-grid imbricate-splay A/B: the probe with `--tilted-imbricate-splay`
/// forced off, then on, on this thread only, sampling uncached columns.
/// `None` below gate 736. Re-centres like `kink_bands_ab_probe` when off and
/// on match at (`cx`, `cz`). Returns the centre used.
pub fn imbricate_splay_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, (i32, i32))> {
    use super::tilted::with_imbricate_splay;
    if !super::tilted::active(cfg.generator_version) { return None; }
    let run = |x: i32, z: i32| {
        let off = with_imbricate_splay(false, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        let on = with_imbricate_splay(true, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        (off, on)
    };
    let (off, on) = run(cx, cz);
    if off != on { return Some((off, on, (cx, cz))); }
    let differs = |x: i32, z: i32| {
        let a = with_imbricate_splay(false, || crate::sample_column_uncached(cfg, x, z));
        let b = with_imbricate_splay(true, || crate::sample_column_uncached(cfg, x, z));
        a.height != b.height || a.surface != b.surface || a.filler != b.filler
    };
    let vm = f64::from(cfg.voxel_meters()).max(0.01);
    let stride = ((512.0 / vm).round() as i32).max(1);
    for ring in 1..=16i32 {
        for j in -ring..=ring {
            for i in -ring..=ring {
                if i.abs() != ring && j.abs() != ring { continue; }
                let (x, z) = (cx.saturating_add(i * stride), cz.saturating_add(j * stride));
                if differs(x, z) {
                    let (off, on) = run(x, z);
                    return Some((off, on, (x, z)));
                }
            }
        }
    }
    Some((off, on, (cx, cz)))
}

/// Same-grid listric-rollover A/B: the probe with `--tilted-listric-rollover`
/// forced off, then on, on this thread only, sampling uncached columns.
/// `None` below gate 736. Re-centres like `imbricate_splay_ab_probe` when off
/// and on match at (`cx`, `cz`). Returns the centre used.
pub fn listric_rollover_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, (i32, i32))> {
    use super::tilted::with_listric_rollover;
    if !super::tilted::active(cfg.generator_version) { return None; }
    let run = |x: i32, z: i32| {
        let off = with_listric_rollover(false, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        let on = with_listric_rollover(true, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        (off, on)
    };
    let (off, on) = run(cx, cz);
    if off != on { return Some((off, on, (cx, cz))); }
    let differs = |x: i32, z: i32| {
        let a = with_listric_rollover(false, || crate::sample_column_uncached(cfg, x, z));
        let b = with_listric_rollover(true, || crate::sample_column_uncached(cfg, x, z));
        a.height != b.height || a.surface != b.surface || a.filler != b.filler
    };
    let vm = f64::from(cfg.voxel_meters()).max(0.01);
    let stride = ((512.0 / vm).round() as i32).max(1);
    for ring in 1..=16i32 {
        for j in -ring..=ring {
            for i in -ring..=ring {
                if i.abs() != ring && j.abs() != ring { continue; }
                let (x, z) = (cx.saturating_add(i * stride), cz.saturating_add(j * stride));
                if differs(x, z) {
                    let (off, on) = run(x, z);
                    return Some((off, on, (x, z)));
                }
            }
        }
    }
    Some((off, on, (cx, cz)))
}

/// Same-grid box-fold A/B: the probe with `--tilted-box-folds` forced off,
/// then on, on this thread only, sampling uncached columns. `None` below gate
/// 736. Re-centres like `listric_rollover_ab_probe`. Returns the centre used.
pub fn box_folds_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, (i32, i32))> {
    use super::tilted::with_box_folds;
    if !super::tilted::active(cfg.generator_version) { return None; }
    let run = |x: i32, z: i32| {
        let off = with_box_folds(false, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        let on = with_box_folds(true, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        (off, on)
    };
    let (off, on) = run(cx, cz);
    if off != on { return Some((off, on, (cx, cz))); }
    let differs = |x: i32, z: i32| {
        let a = with_box_folds(false, || crate::sample_column_uncached(cfg, x, z));
        let b = with_box_folds(true, || crate::sample_column_uncached(cfg, x, z));
        a.height != b.height || a.surface != b.surface || a.filler != b.filler
    };
    let vm = f64::from(cfg.voxel_meters()).max(0.01);
    let stride = ((512.0 / vm).round() as i32).max(1);
    for ring in 1..=16i32 {
        for j in -ring..=ring {
            for i in -ring..=ring {
                if i.abs() != ring && j.abs() != ring { continue; }
                let (x, z) = (cx.saturating_add(i * stride), cz.saturating_add(j * stride));
                if differs(x, z) {
                    let (off, on) = run(x, z);
                    return Some((off, on, (x, z)));
                }
            }
        }
    }
    Some((off, on, (cx, cz)))
}

/// Same-grid whaleback A/B: the probe with `--fine-relief-glacial-whalebacks`
/// forced off, then on, on this thread only, sampling uncached columns.
/// `None` below gate 736. When off and on match at (`cx`, `cz`) the probe
/// re-centres on the first column of square rings 1..=16 at 512 m stride
/// whose height the switch changes. Returns the centre used.
pub fn glacial_whalebacks_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, (i32, i32))> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let run = |x: i32, z: i32| {
        let off = with_glacial_whalebacks(false, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        WHALEBACK_STATS.with(|s| s.set(WhalebackStats::default()));
        let on = with_glacial_whalebacks(true, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        (off, on)
    };
    let (off, on) = run(cx, cz);
    if off != on { return Some((off, on, (cx, cz))); }
    let saved = WHALEBACK_STATS.with(|s| s.get());
    let differs = |x: i32, z: i32| {
        let a = with_glacial_whalebacks(false, || crate::sample_column_uncached(cfg, x, z));
        let b = with_glacial_whalebacks(true, || crate::sample_column_uncached(cfg, x, z));
        a.height != b.height || a.surface != b.surface || a.filler != b.filler
    };
    let vm = f64::from(cfg.voxel_meters()).max(0.01);
    let stride = ((512.0 / vm).round() as i32).max(1);
    for ring in 1..=16i32 {
        for j in -ring..=ring {
            for i in -ring..=ring {
                if i.abs() != ring && j.abs() != ring { continue; }
                let (x, z) = (cx.saturating_add(i * stride), cz.saturating_add(j * stride));
                if differs(x, z) {
                    let (off, on) = run(x, z);
                    return Some((off, on, (x, z)));
                }
            }
        }
    }
    WHALEBACK_STATS.with(|s| s.set(saved));
    Some((off, on, (cx, cz)))
}

/// Directional slope asymmetry of the whaleback switch around (`cx`, `cz`):
/// skewness of forward height steps along world X and Z, whaleback switch
/// forced `on` on this thread, uncached columns. A stoss-and-lee profile
/// gives a skewed step distribution; symmetric ground stays near 0.
/// Returns (skew_x, skew_z); 0 where the window has no relief.
pub fn glacial_whalebacks_slope_skew(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32, on: bool) -> (f64, f64) {
    let step = step.max(1);
    let radius = radius.clamp(step, 256);
    with_glacial_whalebacks(on, || {
        let h = |x: i32, z: i32| f64::from(crate::sample_column_uncached(cfg, x, z).height);
        let (mut dx, mut dz) = (Vec::new(), Vec::new());
        let mut j = -radius;
        while j <= radius {
            let mut i = -radius;
            while i <= radius {
                let (x, z) = (cx.saturating_add(i), cz.saturating_add(j));
                let h0 = h(x, z);
                dx.push(h(x.saturating_add(step), z) - h0);
                dz.push(h(x, z.saturating_add(step)) - h0);
                i += step;
            }
            j += step;
        }
        (skewness(&dx), skewness(&dz))
    })
}

fn skewness(v: &[f64]) -> f64 {
    if v.is_empty() { return 0.0; }
    let n = v.len() as f64;
    let mean = v.iter().sum::<f64>() / n;
    let (m2, m3) = v.iter().fold((0.0, 0.0), |(a, b), x| { let d = x - mean; (a + d * d, b + d * d * d) });
    let (m2, m3) = (m2 / n, m3 / n);
    if m2 <= 1e-12 { 0.0 } else { m3 / m2.powf(1.5) }
}

/// Same-grid slump step A/B: the probe with `--fine-relief-slump-steps`
/// forced off, then on, on this thread only, sampling uncached columns.
/// `None` below gate 736. Re-centres like `micro_ledges_ab_probe`.
pub fn slump_steps_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, (i32, i32))> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let run = |x: i32, z: i32| {
        let off = with_slump_steps(false, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        SLUMP_STATS.with(|s| s.set(SlumpStepStats::default()));
        let on = with_slump_steps(true, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        (off, on)
    };
    let (off, on) = run(cx, cz);
    if off != on { return Some((off, on, (cx, cz))); }
    let differs = |x: i32, z: i32| {
        let a = with_slump_steps(false, || crate::sample_column_uncached(cfg, x, z));
        let b = with_slump_steps(true, || crate::sample_column_uncached(cfg, x, z));
        a.height != b.height || a.surface != b.surface || a.filler != b.filler
    };
    let vm = f64::from(cfg.voxel_meters()).max(0.01);
    let stride = ((512.0 / vm).round() as i32).max(1);
    for ring in 1..=16i32 {
        for j in -ring..=ring {
            for i in -ring..=ring {
                if i.abs() != ring && j.abs() != ring { continue; }
                let (x, z) = (cx.saturating_add(i * stride), cz.saturating_add(j * stride));
                if differs(x, z) {
                    let (off, on) = run(x, z);
                    return Some((off, on, (x, z)));
                }
            }
        }
    }
    Some((off, on, (cx, cz)))
}

/// Same-grid micro-ledge A/B: the probe with `--fine-relief-micro-ledges`
/// forced off, then on, on this thread only, sampling uncached columns.
/// `None` below gate 736. When off and on match at (`cx`, `cz`) the probe
/// re-centres on the first column of square rings 1..=16 at 512 m stride
/// whose height or rock the switch changes. Returns the centre used.
pub fn micro_ledges_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, (i32, i32))> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let run = |x: i32, z: i32| {
        let off = with_micro_ledges(false, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        let on = with_micro_ledges(true, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        (off, on)
    };
    let (off, on) = run(cx, cz);
    if off != on { return Some((off, on, (cx, cz))); }
    let differs = |x: i32, z: i32| {
        let a = with_micro_ledges(false, || crate::sample_column_uncached(cfg, x, z));
        let b = with_micro_ledges(true, || crate::sample_column_uncached(cfg, x, z));
        a.height != b.height || a.surface != b.surface || a.filler != b.filler
    };
    let vm = f64::from(cfg.voxel_meters()).max(0.01);
    let stride = ((512.0 / vm).round() as i32).max(1);
    for ring in 1..=16i32 {
        for j in -ring..=ring {
            for i in -ring..=ring {
                if i.abs() != ring && j.abs() != ring { continue; }
                let (x, z) = (cx.saturating_add(i * stride), cz.saturating_add(j * stride));
                if differs(x, z) {
                    let (off, on) = run(x, z);
                    return Some((off, on, (x, z)));
                }
            }
        }
    }
    Some((off, on, (cx, cz)))
}

/// Same-grid cross-fold A/B: the probe with `--tilted-cross-fold` forced off,
/// then on, on this thread only, sampling uncached columns. `None` below gate
/// 736 (no tilted strata).
pub fn cross_fold_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_cross_fold(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_cross_fold(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid cross-strike fault throw A/B: the probe with
/// `--tilted-fault-throw` forced off, then on, on this thread only, sampling
/// uncached columns. `None` below gate 736 (no tilted strata).
pub fn fault_throw_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_fault_throw(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_fault_throw(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid drag fold A/B: the probe with `--tilted-drag-folds` forced off,
/// then on, on this thread only, sampling uncached columns. `None` below gate
/// 736 (no tilted strata).
pub fn drag_folds_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_drag_folds(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_drag_folds(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid bed-resistance A/B: the probe with `--tilted-bed-resistance`
/// forced off, then on, on this thread only, sampling uncached columns. `None`
/// below gate 736 (no tilted benches).
pub fn bed_resistance_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_bed_resistance(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_bed_resistance(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid fine bedding-parting A/B: the probe with `--tilted-fine-partings`
/// forced off, then on, on this thread only, sampling uncached columns. `None`
/// below gate 736 (no tilted benches).
pub fn fine_partings_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_fine_partings(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_fine_partings(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid fine micro-step A/B: the probe with `--tilted-fine-steps` forced
/// off, then on, on this thread only, sampling uncached columns. `None` below
/// gate 736 (no tilted benches).
pub fn fine_steps_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_fine_steps(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_fine_steps(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid dip-joint A/B: the probe with `--tilted-dip-joints` forced off,
/// then on, on this thread only, sampling uncached columns. `None` below gate
/// 736 (no tilted strata).
pub fn dip_joints_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_dip_joints(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_dip_joints(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid boudinage ledge A/B: the probe with the `tilted_boudinage_ledges`
/// pinch-and-swell forced off, then on, on this thread only, sampling uncached
/// columns. `None` below gate 736 (no tilted strata).
pub fn boudinage_ledges_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_boudinage_ledges(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_boudinage_ledges(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid restraining-bend push-up A/B: the probe with
/// `--tilted-restraining-pushups` forced off, then on, on this thread only,
/// sampling uncached columns. `None` below gate 736 (no tilted strata).
pub fn restraining_pushups_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_restraining_pushups(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_restraining_pushups(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid detachment-core A/B: the probe with the `tilted_detachment_core`
/// system forced off, then on, on this thread only, sampling uncached columns.
/// `None` below gate 736 (no tilted strata).
pub fn detachment_core_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_detachment_core(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_detachment_core(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid domino fault-block A/B: the probe with `--tilted-domino-blocks`
/// forced off, then on, on this thread only, sampling uncached columns. The
/// third value is the share of block evaluations within 10% of a scarp in
/// the on pass (0 when no column reached the fold). `None` below gate 736.
pub fn domino_blocks_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, f64)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_domino_blocks(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    super::tilted::take_domino_tally();
    let on = super::tilted::with_domino_blocks(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let (n, near) = super::tilted::take_domino_tally();
    let share = if n == 0 { 0.0 } else { near as f64 / n as f64 };
    Some((off, on, share))
}

/// Same-grid overturned-limb A/B: the probe with `--tilted-overturned-limbs`
/// forced off, then on, on this thread only, sampling uncached columns. The
/// third value is the share of limb evaluations inside the forelimb hinge
/// span in the on pass (0 when no column reached the fold). `None` below
/// gate 736.
pub fn overturned_limbs_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, f64)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_overturned_limbs(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    super::tilted::take_overturned_tally();
    let on = super::tilted::with_overturned_limbs(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let (n, inside) = super::tilted::take_overturned_tally();
    let share = if n == 0 { 0.0 } else { inside as f64 / n as f64 };
    Some((off, on, share))
}

/// Same-grid oblique transfer-zone ramp A/B: the probe with
/// `--tilted-oblique-ramps` forced off, then on, on this thread only,
/// sampling uncached columns. `None` below gate 736 (no tilted strata).
pub fn oblique_ramps_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_oblique_ramps(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_oblique_ramps(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid foothill bridge A/B: the probe with `--tilted-foothill-bridge`
/// forced off, then on, on this thread only, sampling uncached columns. `None`
/// below gate 737 (no low-hill ramp).
pub fn foothill_bridge_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::low_ramp_active(cfg.generator_version) { return None; }
    let off = super::tilted::with_foothill_bridge(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_foothill_bridge(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid seeded bed-thickness A/B: the probe with
/// `--tilted-bed-thickness` forced off, then on, on this thread only,
/// sampling uncached columns. `None` below gate 736 (no tilted strata).
pub fn bed_thickness_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_bed_thickness(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_bed_thickness(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid soft-bed undercut A/B: the probe with `--tilted-undercut`
/// forced off, then on, on this thread only, sampling uncached columns.
/// `None` below gate 736 (no tilted strata).
pub fn undercut_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::tilted::with_undercut(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_undercut(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid bed-thickness cycle A/B: the probe with
/// `--tilted-bed-thickness-cycle` forced off, then on, on this thread only,
/// sampling uncached columns. `None` below gate 737 (no low-hill ramp).
pub fn bed_thickness_cycle_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !super::tilted::low_ramp_active(cfg.generator_version) { return None; }
    let off = super::tilted::with_bed_thickness_cycle(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_bed_thickness_cycle(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid bed-contact knickpoint A/B: the probe with
/// `--tilted-contact-knickpoints` forced off, then on, on this thread only,
/// sampling uncached columns. When the grid at (`cx`,`cz`) is unchanged it
/// re-centres on the first column (16 rings, 512 m apart) a riser changes and
/// returns that centre. `None` below gate 737 (no low-hill ramp).
pub fn knickpoints_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, (i32, i32))> {
    if !super::tilted::low_ramp_active(cfg.generator_version) { return None; }
    let run = |x: i32, z: i32| {
        let off = super::tilted::with_contact_knickpoints(false, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        let on = super::tilted::with_contact_knickpoints(true, || terrain_probe_with(cfg, x, z, radius, step, crate::sample_column_uncached));
        (off, on)
    };
    let (off, on) = run(cx, cz);
    if off != on { return Some((off, on, (cx, cz))); }
    let differs = |x: i32, z: i32| {
        let a = super::tilted::with_contact_knickpoints(false, || crate::sample_column_uncached(cfg, x, z));
        let b = super::tilted::with_contact_knickpoints(true, || crate::sample_column_uncached(cfg, x, z));
        a.height != b.height || a.surface != b.surface || a.filler != b.filler
    };
    let vm = f64::from(cfg.voxel_meters()).max(0.01);
    let stride = ((512.0 / vm).round() as i32).max(1);
    for ring in 1..=16i32 {
        for j in -ring..=ring {
            for i in -ring..=ring {
                if i.abs() != ring && j.abs() != ring { continue; }
                let (x, z) = (cx.saturating_add(i * stride), cz.saturating_add(j * stride));
                if differs(x, z) {
                    let (off, on) = run(x, z);
                    return Some((off, on, (x, z)));
                }
            }
        }
    }
    Some((off, on, (cx, cz)))
}

/// Same-grid channel bed incision A/B: the probe with `--channel-bed-incision`
/// forced off, then on, on this thread only, sampling uncached columns. `None`
/// below gate 737 (no buried history).
pub fn bed_incision_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !engine_voxel::uses_buried_history(cfg.generator_version) { return None; }
    let off = super::alluvium::with_bed_incision(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::alluvium::with_bed_incision(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid strike-aligned incision A/B: bed incision forced on in both
/// runs, `--channel-strike-incision` forced off then on, on this thread only,
/// sampling uncached columns. `None` below gate 737 or without tilted strata.
pub fn strike_incision_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !engine_voxel::uses_buried_history(cfg.generator_version) || !super::tilted::active(cfg.generator_version) { return None; }
    let run = |strike: bool| super::alluvium::with_bed_incision(true, || super::alluvium::with_strike_incision(strike,
        || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached)));
    let off = run(false);
    let on = run(true);
    Some((off, on))
}

/// Same-grid water-gap notch A/B: `--channel-water-gap-notches` forced off
/// then on, on this thread only, sampling uncached columns. Returns both
/// probes plus the notched column count, mean cut (metres) and the count of
/// notched columns left showing bare bedrock in the on run, and notched
/// columns per step tier (outer, middle, inner).
/// `None` below gate 737 or without tilted strata.
pub fn water_gap_notches_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe, u32, f64, u32, [u32; 3])> {
    if !engine_voxel::uses_buried_history(cfg.generator_version) || !super::tilted::active(cfg.generator_version) { return None; }
    let off = super::alluvium::with_water_gap_notches(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    super::alluvium::water_gap_count_begin();
    let on = super::alluvium::with_water_gap_notches(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let (n, sum, bare, tiers) = super::alluvium::water_gap_count_end();
    Some((off, on, n, if n == 0 { 0.0 } else { sum / f64::from(n) }, bare, tiers))
}

/// Same-grid resistant-cap snap A/B: the probe with `--tilted-cap-snap` forced
/// off, then on, on this thread only, sampling uncached columns. `None` below
/// the tilted-strata gate (no bench contacts to snap).
pub fn cap_snap_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !engine_voxel::uses_tilted_strata(cfg.generator_version) { return None; }
    let off = super::tilted::with_tilted_cap_snap(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_tilted_cap_snap(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

/// Same-grid bench-facing A/B: the probe with gate 740's scarp/dip-slope
/// riser scaling forced off, then on, on this thread only, sampling uncached
/// columns. `None` below gate 740 (benches never read the facing).
pub fn facing_ab_probe(cfg: &crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32) -> Option<(TerrainProbe, TerrainProbe)> {
    if !engine_voxel::uses_thin_interbeds(cfg.generator_version) { return None; }
    let off = super::tilted::with_bench_facing(false, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    let on = super::tilted::with_bench_facing(true, || terrain_probe_with(cfg, cx, cz, radius, step, crate::sample_column_uncached));
    Some((off, on))
}

fn terrain_probe_with(cfg:&crate::WorldSampleConfig, cx: i32, cz: i32, radius: i32, step: i32,
    sample: fn(&crate::WorldSampleConfig, i32, i32) -> crate::ColumnSample) -> TerrainProbe {
    let step = step.max(1);
    let n = (radius.max(step) / step).min(512);
    let side = (2 * n + 1) as usize;
    let vm = f64::from(cfg.voxel_meters());
    super::tilted::cap_count_begin();
    super::tilted::joint_count_begin();
    super::tilted::notch_tally_begin();
    super::tilted::rib_count_begin();
    super::tilted::ledge_count_begin();
    super::tilted::recess_count_begin();
    super::tilted::soft_recess_count_begin();
    super::tilted::scarp_count_begin();
    super::tilted::marker_count_begin();
    super::tilted::knick_count_begin();
    super::alluvium::bed_incision_count_begin();
    let cols: Vec<crate::ColumnSample> = (-n..=n)
        .flat_map(|j| (-n..=n).map(move |i| (i, j)))
        .map(|(i, j)| sample(cfg, cx + i * step, cz + j * step))
        .collect();
    let (snaps, caps) = super::tilted::cap_count_end();
    let joint_stepped = super::tilted::joint_count_end();
    let dip_notch = super::tilted::notch_tally_end();
    let ribbed = super::tilted::rib_count_end();
    let (ledge_reached, ledged) = super::tilted::ledge_count_end();
    let recessed = super::tilted::recess_count_end();
    let soft_recessed = super::tilted::soft_recess_count_end();
    let (scarp_n, scarp_bare) = super::tilted::scarp_count_end();
    let (knick_n, knick_stepped) = super::tilted::knick_count_end();
    let (incised_n, incised_sum, incised_bare) = super::alluvium::bed_incision_count_end();
    let incised_wall = super::alluvium::bed_incision_wall_end();
    let h = |i: usize, j: usize| cols.get(j * side + i).map_or(0.0, |c| f64::from(c.height) * vm);
    let run = f64::from(step) * vm;
    let surf = |i: usize, j: usize| cols.get(j * side + i).map(|c| c.surface);
    let (mut slopes, mut risers, mut channels, mut beds) = (Vec::new(), 0u32, 0u32, Vec::new());
    let mut one_bed = 0u32;
    let mut bands = 0u64;
    let sea = f64::from(cfg.world_y(cfg.water_level()));
    let (mut low_n, mut low_risers, mut low_beds) = (0u32, 0u32, Vec::new());
    let (mut high_n, mut high_digest) = (0u32, 0xcbf2_9ce4_8422_2325u64);
    let (mut foot_n, mut foot_risers, mut foot_beds) = (0u32, 0u32, Vec::new());
    let (mut above_min, mut above_max) = (f64::MAX, f64::MIN);
    for j in 1..side.saturating_sub(1) {
        for i in 1..side.saturating_sub(1) {
            let c = h(i, j);
            let (xl, xr, zl, zr) = (h(i - 1, j), h(i + 1, j), h(i, j - 1), h(i, j + 1));
            let slope = ((xr - xl) / (2.0 * run)).hypot((zr - zl) / (2.0 * run));
            let above = c - sea;
            above_min = above_min.min(above);
            above_max = above_max.max(above);
            if (75.0..120.0).contains(&above) {
                foot_n += 1;
                if slope >= 0.7 {
                    foot_risers += 1;
                    if let Some(col) = cols.get(j * side + i) { foot_beds.push(col.surface as u16); }
                }
            }
            if (25.0..90.0).contains(&above) {
                low_n += 1;
                if slope > 1.0 {
                    low_risers += 1;
                    if let Some(col) = cols.get(j * side + i) { low_beds.push(col.surface as u16); }
                }
            } else if above >= 90.0 {
                high_n += 1;
                let surface = surf(i, j).map_or(u64::MAX, |s| s as u64);
                for v in [i as u64, j as u64, c.to_bits(), surface] {
                    high_digest = (high_digest ^ v).wrapping_mul(0x0100_0000_01b3);
                }
            }
            if slope >= 0.7 {
                risers += 1;
                if let Some(col) = cols.get(j * side + i) { beds.push(col.surface as u16); }
                // Higher neighbour on the steeper axis: the face above this column.
                let up = if (xr - xl).abs() >= (zr - zl).abs() {
                    if xr >= xl { (i + 1, j) } else { (i - 1, j) }
                } else if zr >= zl { (i, j + 1) } else { (i, j - 1) };
                if surf(i, j).is_some() && surf(i, j) == surf(up.0, up.1) { one_bed += 1; }
                if let (Some(low), Some(high)) = (cols.get(j * side + i), cols.get(up.1 * side + up.0)) {
                    let (ux, uz) = (cx + (up.0 as i32 - n) * step, cz + (up.1 as i32 - n) * step);
                    bands += u64::from(face_runs(cfg, ux, uz, *high, low.height));
                }
            }
            if (xl.min(xr) - c >= 0.5) || (zl.min(zr) - c >= 0.5) { channels += 1; }
            slopes.push(slope);
        }
    }
    let samples = slopes.len() as u32;
    let marker_hits = super::tilted::marker_count_end();
    if samples == 0 { return TerrainProbe::default(); }
    slopes.sort_by(f64::total_cmp);
    beds.sort_unstable();
    beds.dedup();
    low_beds.sort_unstable();
    low_beds.dedup();
    foot_beds.sort_unstable();
    foot_beds.dedup();
    let total = f64::from(samples);
    let slope_mean = slopes.iter().sum::<f64>() / total;
    let slope_variance = slopes.iter().map(|s| (s - slope_mean) * (s - slope_mean)).sum::<f64>() / total;
    let (mut steps_x, mut steps_z) = (Vec::new(), Vec::new());
    for j in 0..side {
        for i in 0..side.saturating_sub(1) {
            steps_x.push(h(i + 1, j) - h(i, j));
            steps_z.push(h(j, i + 1) - h(j, i));
        }
    }
    let slope_skew = 0.5 * (skewness(&steps_x).abs() + skewness(&steps_z).abs());
    let step_n = steps_x.len() + steps_z.len();
    let micro = steps_x.iter().chain(&steps_z).filter(|d| (1.0..=3.0).contains(&d.abs())).count();
    let micro_step_density = if step_n == 0 { 0.0 } else { micro as f64 / step_n as f64 };
    TerrainProbe {
        samples,
        riser_fraction: f64::from(risers) / total,
        drainage_density: f64::from(channels) / total,
        exposed_bed_variety: beds.len() as u32,
        median_slope: slopes.get(slopes.len() / 2).copied().unwrap_or(0.0),
        single_bed_risers: if risers == 0 { 0.0 } else { f64::from(one_bed) / f64::from(risers) },
        face_bands: if risers == 0 { 0.0 } else { bands as f64 / f64::from(risers) },
        low_hill_samples: low_n,
        low_hill_riser_fraction: if low_n == 0 { 0.0 } else { f64::from(low_risers) / f64::from(low_n) },
        low_hill_bed_variety: low_beds.len() as u32,
        high_columns: high_n,
        high_digest,
        resistant_cap_benches: if snaps == 0 { 0.0 } else { f64::from(caps) / f64::from(snaps) },
        joint_stepped_benches: joint_stepped,
        rib_column_share: if cols.is_empty() { 0.0 } else { (f64::from(ribbed) / cols.len() as f64).min(1.0) },
        scarp_samples: scarp_n,
        scarp_bare_fraction: if scarp_n == 0 { 0.0 } else { f64::from(scarp_bare) / f64::from(scarp_n) },
        marker_bed_hits: marker_hits,
        fault_recess_samples: recessed,
        contact_riser_share: if knick_n == 0 { 0.0 } else { f64::from(knick_stepped) / f64::from(knick_n) },
        contact_bench_samples: knick_n,
        contact_riser_samples: knick_stepped,
        soft_recess_samples: soft_recessed,
        bed_incision_samples: incised_n,
        bed_incision_mean_m: if incised_n == 0 { 0.0 } else { incised_sum / f64::from(incised_n) },
        bed_incision_bare_samples: incised_bare,
        bed_incision_wall_samples: incised_wall,
        above_sea_min_m: above_min,
        above_sea_max_m: above_max,
        ledge_column_share: if cols.is_empty() { 0.0 } else { (f64::from(ledged) / cols.len() as f64).min(1.0) },
        foothill_samples: foot_n,
        foothill_riser_fraction: if foot_n == 0 { 0.0 } else { f64::from(foot_risers) / f64::from(foot_n) },
        foothill_bed_variety: foot_beds.len() as u32,
        interbed_ledge_reach: if cols.is_empty() { 0.0 } else { (f64::from(ledge_reached) / cols.len() as f64).min(1.0) },
        slope_variance,
        slope_skew,
        micro_step_density,
        dip_notch,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ground(collision: f64, sediment_m: f64, slope: f64) -> Ground {
        Ground { collision, rift: 0.0, former_ice: 0.0, sediment_m, slope, wet: 0.5 }
    }

    #[test]
    fn relief_is_bounded_and_filtered_out_for_coarse_samples() {
        let (plain, crag) = (ground(0.0, 12.0, 0.01), ground(1.0, 0.0, 0.4));
        let (mut low, mut high) = (f64::MAX, f64::MIN);
        for i in 0..4000 {
            let p = DVec3::new(30_600.0, f64::from(i) * 3.7, f64::from(i % 61) * 11.3);
            for g in [&plain, &crag] {
                let d = upland(7, p, 1.0, g);
                low = low.min(d);
                high = high.max(d);
                assert_eq!(upland(7, p, 400.0, g), 0.0);
                assert_eq!(shore(7, p, 400.0, SEA, g), 0.0);
            }
        }
        assert!(low > -12.0 && high < 28.0, "{low} {high}");
        assert!(high - low > 6.0, "relief too flat: {low} {high}");
    }

    #[test]
    fn shore_forms_stay_in_their_band() {
        let p = DVec3::new(30_600.0, 211.0, -87.0);
        assert_eq!(shore(7, p, 1.0, SEA + 40.0, &ground(1.0, 0.0, 0.3)), 0.0);
        assert_eq!(shore(7, p, 1.0, SEA - 40.0, &ground(1.0, 0.0, 0.3)), 0.0);
        // Dunes only raise sand; they never cut below the beach.
        for i in 0..500 {
            let q = p + DVec3::new(0.0, f64::from(i) * 2.3, f64::from(i) * 1.1);
            assert!(shore(7, q, 1.0, SEA + 5.0, &ground(0.0, 40.0, 0.02)) >= 0.0);
        }
    }
}
