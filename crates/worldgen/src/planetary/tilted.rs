//! Generator 736 tilted strata in Planet mountain belts.
//!
//! The solved beds of a history column are level, and the bed frame of
//! generator 304 tilts them by about a degree, so benches ran along the
//! contours. Ranges built by plate collision are thrust sheets: their beds dip
//! at 20 to 45 degrees, one flank is a smooth slab along a bed and the other a
//! scarp that cuts across the beds (Mount Rundle). Here a seeded fold lifts
//! the beds by up to a few hundred metres, so `elevation + fold` is the
//! structural height of a point; `geo::strata` lays formations along it and
//! gives both the benched shape and the rock, so a slab, its ledges and its
//! colour bands agree.
//!
//! Only visible cover, voxel rock and the carved surface read this; the
//! planet solve and its river erosion keep the history beds, so 736 shares
//! generator 734's solve. Every value is a function of seed and position.
use super::smooth;
use crate::geo::strata;
use engine_content::BlockId;
use glam::DVec3;

pub(super) fn active(generator: u32) -> bool { engine_voxel::uses_tilted_strata(generator) }

/// A seeded unit vector in body space.
fn axis(seed: u32, salt: u32) -> DVec3 {
    let (jitter, spacing) = super::carve::corner(seed ^ 0x0736_0000, i64::from(salt), 736, -736);
    DVec3::new(jitter.x, jitter.y + spacing * 0.5, jitter.z).normalize_or(DVec3::X)
}

/// Structural lift of the beds at body point `p`, metres. Regional slopes
/// reach about 0.46 (25 degrees) and 0.8 where two folds add.
fn fold(seed: u32, p: DVec3) -> f64 {
    let (a, b, c) = (axis(seed, 1), axis(seed, 2), axis(seed, 3));
    let (phase, culmination) = if fold_plunge_enabled() { fold_plunge(seed, a, p) } else { (0.0, 0.0) };
    let main_phase = p.dot(a) / 610.0 + 1.3 * (p.dot(b) / 940.0).sin() + phase;
    // Tear faults shift the fold phase laterally across narrow zones. Off
    // keeps the exact old expression.
    let main_phase = if tear_faults_enabled() { main_phase + tear_fault_offset(seed, a, b, p) } else { main_phase };
    // Thrust asymmetry skews the main harmonic: gentle dip slab on one
    // flank, steeper scarp on the other. Off keeps the exact old expression.
    let main = if thrust_asymmetry_enabled() {
        main_phase.sin() + THRUST_SKEW * (2.0 * main_phase).sin()
    } else {
        main_phase.sin()
    };
    // Chevron hinges add a bounded third harmonic, normalized so the peak
    // lift of the pure sine is kept. Off keeps the exact old expression.
    let main = if chevron_hinges_enabled() {
        CHEVRON_FOLD_TALLY.with(|c| c.set(c.get().saturating_add(1)));
        (main + CHEVRON_HARMONIC * (3.0 * main_phase).sin()) * CHEVRON_NORM
    } else {
        main
    };
    // Box folds add bounded odd harmonics: steeper limbs, flatter crests.
    // Clamped so the 280 m peak lift is never exceeded. Off keeps the exact
    // old expression.
    let main = if box_folds_enabled() {
        ((main + BOX_FOLD_H3 * (3.0 * main_phase).sin() - BOX_FOLD_H5 * (5.0 * main_phase).sin()) * BOX_FOLD_NORM)
            .clamp(-1.0, 1.0)
    } else {
        main
    };
    let base = 280.0 * main
        + 90.0 * (p.dot(b) / 270.0 + p.dot(c) / 390.0 + 2.0).sin()
        + 14.0 * (p.dot(c) / 61.0 - p.dot(a) / 83.0).sin()
        + culmination;
    let base = if cross_fold_enabled() { base + cross_fold(seed, a, p) } else { base };
    let base = if drag_folds_enabled() { base + drag_folds(p, c, main_phase) } else { base };
    let base = if fault_throw_enabled() { base + strike_fault_throw(seed, a, p) } else { base };
    let base = if kink_bands_enabled() { base + kink_bands(seed, a, p) } else { base };
    let base = if imbricate_splay_enabled() { base + imbricate_splay(seed, a, b, p) } else { base };
    let base = if bed_thickness_warp_enabled() { base + bed_thickness_warp(seed, p) } else { base };
    let base = if listric_rollover_enabled() { base + listric_rollover(seed, a, b, p) } else { base };
    let base = if ramp_flat_enabled() { base + ramp_flat_step(seed, a, p, main_phase) } else { base };
    let base = if pop_up_wedge_enabled() { base + pop_up_wedge(seed, a, b, p, main_phase) } else { base };
    let base = if crestal_grabens_enabled() { base + crestal_grabens(seed, a, b, p, main_phase) } else { base };
    let base = if duplex_horses_enabled() { base + duplex_horses(seed, a, b, p) } else { base };
    let base = if monocline_flexure_enabled() { base + monocline_flexure(seed, a, b, p) } else { base };
    let base = if relay_ramp_enabled() { base + relay_ramp(seed, a, b, p) } else { base };
    let base = if backthrust_steps_enabled() { base + backthrust_steps(seed, a, b, p, main_phase) } else { base };
    let base = if antiformal_stack_enabled() { base + antiformal_stack(seed, a, b, p, main_phase) } else { base };
    let base = if rollover_faults_enabled() { base + rollover_fault_throw(seed, a, b, p) } else { base };
    let base = if dip_joints_enabled() { base + dip_joints(seed, a, p, main_phase) } else { base };
    let base = if thrust_window_enabled() { base + thrust_window_offset(seed, a, b, p, base) } else { base };
    let base = if breached_anticline_enabled() { base + breached_anticline(seed, a, b, p, main_phase) } else { base };
    let base = if parasitic_folds_enabled() { base + parasitic_folds(seed, a, b, p, main_phase) } else { base };
    let base = if piercement_domes_enabled() { base + piercement_domes(seed, p) } else { base };
    let base = if triangle_zone_enabled() { base + triangle_zone_wedge(seed, a, b, p, main_phase) } else { base };
    let base = if fault_propagation_enabled() { base + fault_propagation_forelimb(seed, a, b, p, main_phase) } else { base };
    let base = if klippe_outliers_enabled() { base + klippe_outliers(seed, a, b, p, base) } else { base };
    let base = if perched_synclines_enabled() { base + perched_synclines(seed, a, b, p, main_phase) } else { base };
    let base = if flower_structures_enabled() { base + flower_structures(seed, a, b, p) } else { base };
    let base = if inverted_buttress_enabled() { base + inverted_buttress(seed, a, b, p, main_phase) } else { base };
    let base = if flatiron_fold_facets_enabled() { base + flatiron_facets(seed, a, b, p, main_phase) } else { base };
    let base = if oblique_ramps_enabled() { base + oblique_ramps(seed, a, b, p, main_phase) } else { base };
    let base = if overturned_limbs_enabled() { base + overturned_fold_limbs(seed, a, b, p, main_phase) } else { base };
    let base = if en_echelon_folds_enabled() { base + en_echelon_folds(seed, a, b, p, main_phase) } else { base };
    let base = if domino_blocks_enabled() { base + domino_blocks(seed, a, b, p) } else { base };
    let base = if detachment_core_enabled() { base + detachment_core_thickening(seed, a, b, p, main_phase) } else { base };
    let base = if rim_synclines_enabled() { base + rim_syncline_moats(seed, a, b, p) } else { base };
    let base = if boudinage_lenses_enabled() { base + boudinage_lenses(seed, a, b, p, main_phase) } else { base };
    let base = if axial_cleavage_enabled() { base + axial_cleavage_steps(seed, a, b, p, main_phase) } else { base };
    let base = if cuesta_benches_enabled() { base + cuesta_benches(seed, a, b, p, main_phase) } else { base };
    let base = if pull_apart_basins_enabled() { base + pull_apart_basins(seed, a, b, p) } else { base };
    let base = if restraining_pushups_enabled() { base + restraining_bend_pushups(seed, a, b, p) } else { base };
    let base = if horst_graben_enabled() { base + horst_graben_steps(seed, a, b, p) } else { base };
    let base = if half_graben_steps_enabled() { base + half_graben_steps(seed, a, b, p) } else { base };
    let base = if hogback_ridges_enabled() { base + hogback_ridges(seed, a, b, p, main_phase) } else { base };
    let base = if flexural_slip_steps_enabled() { base + flexural_slip_steps(seed, a, b, p, main_phase) } else { base };
    if unconformity_cap_enabled() { unconformity_cap(seed, p, base) } else { base }
}

/// Half width of the unconformity transition band, metres (18 m band).
const UNCONFORMITY_HALF_BAND_M: f64 = 9.0;
/// Share of the fold lift above the horizon removed by the cap.
const UNCONFORMITY_DAMP: f64 = 0.75;

/// Angular unconformity cap switch; off by default. Set once at startup
/// (`--tilted-unconformity-cap`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate).
static UNCONFORMITY_CAP_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Truncate fold lift above a seeded unconformity horizon (startup only).
pub fn set_tilted_unconformity_cap(on: bool) {
    UNCONFORMITY_CAP_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup unconformity cap switch as set by `--tilted-unconformity-cap`, for
/// run labels in measurement output (ignores the probe-only thread override).
pub fn tilted_unconformity_cap_on() -> bool {
    UNCONFORMITY_CAP_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn unconformity_cap_enabled() -> bool {
    UNCONFORMITY_FORCE
        .with(|f| f.get())
        .unwrap_or_else(|| UNCONFORMITY_CAP_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the unconformity cap switch on this thread (A/B probes).
    static UNCONFORMITY_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// Probe-only tally on this thread: (capped fold evaluations, evaluations
    /// inside the transition band). Saturating; never read by generation.
    static UNCONFORMITY_TALLY: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((0, 0)) };
}

/// Run `f` with the unconformity cap forced on or off on this thread only,
/// then restore the previous override. Callers must sample uncached columns.
pub(super) fn with_unconformity_cap<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = UNCONFORMITY_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    UNCONFORMITY_FORCE.with(|c| c.set(prev));
    out
}

/// Reset this thread's unconformity tally and return the previous one.
pub(super) fn take_unconformity_tally() -> (u64, u64) {
    UNCONFORMITY_TALLY.with(|c| c.replace((0, 0)))
}

/// `--tilted-unconformity-cap`: a seeded regional horizon (60-180 m of fold
/// lift, swelling +/-25 m over about 12 km) above which the fold is damped by
/// 75%, so flatter cap beds lie across the steep limbs below. A smoothstep
/// over an 18 m band blends the damping in; the result stays continuous and
/// monotone in `base_fold`. Pure in seed and position.
fn unconformity_cap(seed: u32, p: DVec3, base_fold: f64) -> f64 {
    if !base_fold.is_finite() || !p.is_finite() { return base_fold; }
    let d = axis(seed, 5);
    let phase = std::f64::consts::TAU * fault_hash(seed, 321, 0);
    let horizon = 60.0 + 120.0 * fault_hash(seed, 320, 0) + 25.0 * (p.dot(d) / 1900.0 + phase).sin();
    let x = base_fold - horizon;
    let w = UNCONFORMITY_HALF_BAND_M;
    let t = ((x + w) / (2.0 * w)).clamp(0.0, 1.0);
    let s = t * t * (3.0 - 2.0 * t);
    let contact = u64::from(x.abs() <= w);
    UNCONFORMITY_TALLY.with(|c| {
        let (n, k) = c.get();
        c.set((n.saturating_add(1), k.saturating_add(contact)));
    });
    base_fold - UNCONFORMITY_DAMP * s * x
}

/// Dip-axis spacing of monocline hinges, metres.
const MONOCLINE_WAVELENGTH_M: f64 = 310.0;
/// Hinge half width of the `tanh` step, metres.
const MONOCLINE_HINGE_M: f64 = 26.0;
/// Bound on the monocline lift magnitude, metres.
const MONOCLINE_MAX_M: f64 = 42.0;

/// Monocline drape switch; off by default. Set once at startup
/// (`--tilted-monocline-flexure`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate).
static MONOCLINE_FLEXURE_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add asymmetric monocline drape steps to tilted strata (startup only).
pub fn set_tilted_monocline_flexure(on: bool) {
    MONOCLINE_FLEXURE_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup monocline drape switch as set by `--tilted-monocline-flexure`, for
/// run labels in measurement output (ignores the probe-only thread override).
pub fn tilted_monocline_flexure_on() -> bool {
    MONOCLINE_FLEXURE_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn monocline_flexure_enabled() -> bool {
    MONOCLINE_FORCE
        .with(|f| f.get())
        .unwrap_or_else(|| MONOCLINE_FLEXURE_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the monocline drape switch on this thread (A/B probes).
    static MONOCLINE_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with the monocline drape forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_monocline_flexure<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = MONOCLINE_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    MONOCLINE_FORCE.with(|c| c.set(prev));
    out
}

/// `--tilted-monocline-flexure`: one asymmetric drape step per 310 m along the
/// dip axis `a`. A `tanh` hinge (26 m half width) climbs with a seeded 40-50
/// degree limb, and a gentle linear back-slope returns the beds so the profile
/// is periodic and continuous. Step height varies along strike `b` per
/// 310 m cell via `fault_hash`, smoothly blended. Pure in seed and position;
/// clamped to +/-42 m.
fn monocline_flexure(seed: u32, a: DVec3, b: DVec3, p: DVec3) -> f64 {
    let (u, v) = (p.dot(a), p.dot(b));
    if !u.is_finite() || !v.is_finite() { return 0.0; }
    let lambda = MONOCLINE_WAVELENGTH_M;
    let w = MONOCLINE_HINGE_M;
    let offset = fault_hash(seed, 290, 0);
    let d = ((u / lambda + offset).rem_euclid(1.0) - 0.5) * lambda;
    // Exactly zero at both period ends: tanh step minus its matching ramp.
    let edge = (0.5 * lambda / w).tanh();
    let shape = (d / w).tanh() - edge * (2.0 * d / lambda);
    // Limb slope tan(40..50 deg) at the hinge sets the half step height.
    let limb_deg = 40.0 + 10.0 * fault_hash(seed, 291, 0);
    let half = limb_deg.to_radians().tan() * w;
    let sv = v / lambda;
    let cell = sv.floor();
    let t = sv - cell;
    let t = t * t * (3.0 - 2.0 * t);
    let cell = cell as i64;
    let m0 = fault_hash(seed, 292, cell);
    let m1 = fault_hash(seed, 292, cell.wrapping_add(1));
    let strike = 0.5 + 0.5 * (m0 + (m1 - m0) * t);
    (half * strike * shape).clamp(-MONOCLINE_MAX_M, MONOCLINE_MAX_M)
}

/// Strike-axis spacing of en-echelon relay ramps, metres.
const RELAY_WAVELENGTH_M: f64 = 420.0;
/// Half width of the `tanh` transfer zone across a relay ramp, metres.
const RELAY_TRANSFER_M: f64 = 45.0;
/// Bound on the relay ramp lift magnitude, metres.
const RELAY_MAX_M: f64 = 38.0;
/// Obliquity of relay ramps: dip-axis metres per strike metre.
const RELAY_OBLIQUITY: f64 = 0.6;

/// Relay ramp switch; off by default. Set once at startup
/// (`--tilted-relay-ramp`) before any chunk generates. Off leaves terrain
/// byte-identical (gates 736/737, no new gate).
static RELAY_RAMP_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add en-echelon fold relay ramps to tilted strata (startup only).
pub fn set_tilted_relay_ramp(on: bool) {
    RELAY_RAMP_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup relay ramp switch as set by `--tilted-relay-ramp`, for run labels
/// in measurement output (ignores the probe-only thread override).
pub fn tilted_relay_ramp_on() -> bool {
    RELAY_RAMP_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn relay_ramp_enabled() -> bool {
    RELAY_RAMP_FORCE
        .with(|f| f.get())
        .unwrap_or_else(|| RELAY_RAMP_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the relay ramp switch on this thread (A/B probes).
    static RELAY_RAMP_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with relay ramps forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
#[allow(dead_code)]
pub(super) fn with_relay_ramp<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = RELAY_RAMP_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    RELAY_RAMP_FORCE.with(|c| c.set(prev));
    out
}

/// `--tilted-relay-ramp`: en-echelon fold segments. Strike `b` is cut into
/// 420 m cells along lines skewed toward the dip axis, so each boundary is an
/// oblique ramp. Every cell carries a seeded lift in [-1, 1] x 38 m, and a
/// `tanh` transfer (45 m half width, normalized to reach the neighbour value
/// exactly at mid cell) hands the anticline from one segment to the next.
/// Continuous and pure in seed and position; clamped to +/-38 m.
fn relay_ramp(seed: u32, a: DVec3, b: DVec3, p: DVec3) -> f64 {
    let (u, v) = (p.dot(a), p.dot(b));
    if !u.is_finite() || !v.is_finite() { return 0.0; }
    let lambda = RELAY_WAVELENGTH_M;
    let w = RELAY_TRANSFER_M;
    let offset = fault_hash(seed, 310, 0);
    let sv = (v + RELAY_OBLIQUITY * u) / lambda + offset;
    let k = sv.round();
    let d = (sv - k) * lambda;
    let edge = (0.5 * lambda / w).tanh();
    let s = 0.5 + 0.5 * ((d / w).tanh() / edge).clamp(-1.0, 1.0);
    let k = k as i64;
    let m0 = 2.0 * fault_hash(seed, 311, k.wrapping_sub(1)) - 1.0;
    let m1 = 2.0 * fault_hash(seed, 311, k) - 1.0;
    (RELAY_MAX_M * (m0 + (m1 - m0) * s)).clamp(-RELAY_MAX_M, RELAY_MAX_M)
}

/// Dip-axis spacing of antithetic backthrust steps, metres.
const BACKTHRUST_WAVELENGTH_M: f64 = 240.0;
/// Half width of the `tanh` backthrust step, metres.
const BACKTHRUST_STEP_M: f64 = 18.0;
/// Bound on the backthrust lift magnitude, metres.
const BACKTHRUST_MAX_M: f64 = 34.0;

/// Backthrust step switch; off by default. Set once at startup
/// (`--tilted-backthrust-steps`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate).
static BACKTHRUST_STEPS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add antithetic backthrust steps to tilted strata (startup only).
pub fn set_tilted_backthrust_steps(on: bool) {
    BACKTHRUST_STEPS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup backthrust switch as set by `--tilted-backthrust-steps`, for run
/// labels in measurement output (ignores the probe-only thread override).
pub fn tilted_backthrust_steps_on() -> bool {
    BACKTHRUST_STEPS_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn backthrust_steps_enabled() -> bool {
    BACKTHRUST_FORCE
        .with(|f| f.get())
        .unwrap_or_else(|| BACKTHRUST_STEPS_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the backthrust step switch on this thread (A/B probes).
    static BACKTHRUST_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with backthrust steps forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_backthrust_steps<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = BACKTHRUST_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    BACKTHRUST_FORCE.with(|c| c.set(prev));
    out
}

/// `--tilted-backthrust-steps`: conjugate reverse-fault steps that face the
/// opposite way to the main thrust sheet. One `tanh` step (18 m half width)
/// per 240 m climbs toward `-a`, against the dip axis, with a matching linear
/// ramp so the profile is periodic and continuous. Strongest on the fold limbs
/// (`|cos(main_phase)|`), step height varies along strike `b` per 240 m cell
/// via `fault_hash`, smoothly blended. Pure in seed and position; clamped to
/// +/-34 m.
fn backthrust_steps(seed: u32, a: DVec3, b: DVec3, p: DVec3, main_phase: f64) -> f64 {
    let (u, v) = (p.dot(a), p.dot(b));
    if !u.is_finite() || !v.is_finite() || !main_phase.is_finite() { return 0.0; }
    let lambda = BACKTHRUST_WAVELENGTH_M;
    let w = BACKTHRUST_STEP_M;
    let offset = fault_hash(seed, 300, 0);
    // Mirrored along the dip axis: the scarp faces opposite to the thrust.
    let d = ((-u / lambda + offset).rem_euclid(1.0) - 0.5) * lambda;
    let edge = (0.5 * lambda / w).tanh();
    let shape = (d / w).tanh() - edge * (2.0 * d / lambda);
    let sv = v / lambda;
    let cell = sv.floor();
    let t = sv - cell;
    let t = t * t * (3.0 - 2.0 * t);
    let cell = cell as i64;
    let m0 = fault_hash(seed, 301, cell);
    let m1 = fault_hash(seed, 301, cell.wrapping_add(1));
    let strike = 0.4 + 0.6 * (m0 + (m1 - m0) * t);
    let limb = main_phase.cos().abs();
    (0.5 * BACKTHRUST_MAX_M * strike * limb * shape).clamp(-BACKTHRUST_MAX_M, BACKTHRUST_MAX_M)
}

/// Dip-axis spacing of one antiformal stack (all horses), metres.
const ANTIFORMAL_WAVELENGTH_M: f64 = 330.0;
/// Half width of each `tanh` horse step, metres.
const ANTIFORMAL_STEP_M: f64 = 14.0;
/// Number of stacked horses per stack.
const ANTIFORMAL_HORSES: usize = 3;
/// Bound on the total stack lift magnitude, metres.
const ANTIFORMAL_MAX_M: f64 = 55.0;

/// Antiformal stack switch; off by default. Set once at startup
/// (`--tilted-antiformal-stack`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate).
static ANTIFORMAL_STACK_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add antiformal thrust-stack steps at fold crests (startup only).
pub fn set_tilted_antiformal_stack(on: bool) {
    ANTIFORMAL_STACK_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup antiformal stack switch as set by `--tilted-antiformal-stack`, for
/// run labels in measurement output.
pub fn tilted_antiformal_stack_on() -> bool {
    ANTIFORMAL_STACK_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn antiformal_stack_enabled() -> bool {
    ANTIFORMAL_STACK_ON.load(std::sync::atomic::Ordering::Relaxed)
}

/// `--tilted-antiformal-stack`: horses of a duplex stacked over the fold
/// crest. Three `tanh` steps (14 m half width) per 330 m along the dip axis
/// `a`, each with a matching linear ramp so the profile stays periodic and
/// continuous; horse heights come from `fault_hash` and blend smoothly along
/// strike `b` per 330 m cell. Weighted by `max(sin(main_phase), 0)^2`, so the
/// stack lives on crests and vanishes in troughs. Pure in seed and position;
/// clamped to +/-55 m.
fn antiformal_stack(seed: u32, a: DVec3, b: DVec3, p: DVec3, main_phase: f64) -> f64 {
    let (u, v) = (p.dot(a), p.dot(b));
    if !u.is_finite() || !v.is_finite() || !main_phase.is_finite() { return 0.0; }
    let crest = main_phase.sin().max(0.0);
    let crest = crest * crest;
    if crest <= 0.0 { return 0.0; }
    let lambda = ANTIFORMAL_WAVELENGTH_M;
    let w = ANTIFORMAL_STEP_M;
    let edge = (0.5 * lambda / w).tanh();
    let sv = v / lambda;
    let cell = sv.floor();
    let t = sv - cell;
    let t = t * t * (3.0 - 2.0 * t);
    let cell = cell as i64;
    let offset = fault_hash(seed, 7360, 0);
    let per_horse = ANTIFORMAL_MAX_M / ANTIFORMAL_HORSES as f64;
    let mut lift = 0.0;
    for k in 0..ANTIFORMAL_HORSES {
        let salt = 7361 + k as u32;
        let shift = (k as f64 + 0.25 * fault_hash(seed, 7364, k as i64)) / ANTIFORMAL_HORSES as f64;
        let d = ((u / lambda + offset + shift).rem_euclid(1.0) - 0.5) * lambda;
        let shape = (d / w).tanh() - edge * (2.0 * d / lambda);
        let m0 = fault_hash(seed, salt, cell);
        let m1 = fault_hash(seed, salt, cell.wrapping_add(1));
        let height = 0.5 + 0.5 * (m0 + (m1 - m0) * t);
        lift += per_horse * height * shape;
    }
    (crest * lift).clamp(-ANTIFORMAL_MAX_M, ANTIFORMAL_MAX_M)
}

/// Dip-axis wavelength of one ramp-flat step, metres.
const RAMP_FLAT_WAVELENGTH_M: f64 = 220.0;
/// Fraction of each wavelength taken by the steep ramp; the rest is flat.
const RAMP_FLAT_RAMP_FRACTION: f64 = 0.3;
/// Ramp slope, tan(35 degrees).
const RAMP_FLAT_RAMP_SLOPE: f64 = 0.700_207_5;
/// Bound on the ramp-flat lift magnitude, metres.
const RAMP_FLAT_MAX_M: f64 = 35.0;

/// `--tilted-ramp-flat`: fault-bend ramp-flat profile along the dip axis `a`.
/// Each 220 m wavelength climbs a steep ramp (about 35 degrees) over 30% of
/// its length and stays flat for the rest; the mean climb is removed so the
/// lift is periodic and centred. It is strongest on the fold limbs
/// (`|cos(main_phase)|`) and fades on crests and troughs. Pure in seed and
/// position; clamped to +/-35 m.
fn ramp_flat_step(seed: u32, a: DVec3, p: DVec3, main_phase: f64) -> f64 {
    let u = p.dot(a);
    if !u.is_finite() || !main_phase.is_finite() { return 0.0; }
    let offset = fault_hash(seed, 250, 0);
    let t = (u / RAMP_FLAT_WAVELENGTH_M + offset).rem_euclid(1.0);
    let f = RAMP_FLAT_RAMP_FRACTION;
    let rise = RAMP_FLAT_RAMP_SLOPE * f * RAMP_FLAT_WAVELENGTH_M;
    // Staircase minus its mean trend: zero at both ends of the period, so the
    // profile is continuous; peak (1 - f) * rise at the ramp top.
    let detrended = rise * ((t / f).min(1.0) - t) - 0.5 * rise * (1.0 - f);
    let limb = 0.5 + 0.5 * main_phase.cos().abs();
    (detrended * limb).clamp(-RAMP_FLAT_MAX_M, RAMP_FLAT_MAX_M)
}

/// Ramp-flat switch; off by default. Set once at startup
/// (`--tilted-ramp-flat`) before any chunk generates. Off leaves terrain
/// byte-identical (gates 736/737, no new gate).
static RAMP_FLAT_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add fault-bend ramp-flat steps to the tilted beds (startup only).
pub fn set_tilted_ramp_flat(on: bool) {
    RAMP_FLAT_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn ramp_flat_enabled() -> bool {
    RAMP_FLAT_FORCE.with(|f| f.get()).unwrap_or_else(|| RAMP_FLAT_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the ramp-flat switch on this thread.
    static RAMP_FLAT_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with ramp-flat steps forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
#[allow(dead_code)]
pub(super) fn with_ramp_flat<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = RAMP_FLAT_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    RAMP_FLAT_FORCE.with(|c| c.set(prev));
    out
}

/// Dip-axis spacing of pop-up wedges, metres.
const POP_UP_WEDGE_SPACING_M: f64 = 260.0;
/// Conjugate flank slope, tan(28 degrees).
const POP_UP_WEDGE_FLANK_SLOPE: f64 = 0.531_709_4;
/// Peak wedge height above the footwall, metres.
const POP_UP_WEDGE_HEIGHT_M: f64 = 32.0;
/// Width of the flat wedge crown along the dip axis, metres.
const POP_UP_WEDGE_CROWN_M: f64 = 60.0;
/// Bound on the pop-up lift magnitude, metres.
const POP_UP_WEDGE_MAX_M: f64 = 32.0;

/// `--tilted-pop-up-wedge`: conjugate back-thrust pop-up wedges along the dip
/// axis `a`. Every 260 m a block rises between a fore-thrust and a back-thrust
/// that dip toward each other: two opposing 28 degree flanks and a flat crown,
/// so a belt shows bedrock scarps facing both ways. Each wedge gets a seeded
/// height (60-100%) and a gentle seeded strike drift along `b`; the fixed
/// mean of a full-height wedge is removed, so the term stays continuous at
/// wedge edges and is centred. Strongest near fold crests and troughs
/// (`|sin(main_phase)|`). Pure in seed and position; clamped to +/-32 m.
fn pop_up_wedge(seed: u32, a: DVec3, b: DVec3, p: DVec3, main_phase: f64) -> f64 {
    let (u, v) = (p.dot(a), p.dot(b));
    if !u.is_finite() || !v.is_finite() || !main_phase.is_finite() { return 0.0; }
    let offset = fault_hash(seed, 280, 0);
    let drift = 0.18 * (v / 1_150.0 + 6.283_185_3 * fault_hash(seed, 282, 0)).sin();
    let s = u / POP_UP_WEDGE_SPACING_M + offset + drift;
    let cell = s.floor();
    let x = (s - cell) * POP_UP_WEDGE_SPACING_M;
    let flank = POP_UP_WEDGE_HEIGHT_M / POP_UP_WEDGE_FLANK_SLOPE;
    // Trapezoid: rise on the fore-thrust, crown, fall on the back-thrust,
    // footwall flat for the rest of the period.
    let unit = if x < flank {
        x / flank
    } else if x < flank + POP_UP_WEDGE_CROWN_M {
        1.0
    } else if x < 2.0 * flank + POP_UP_WEDGE_CROWN_M {
        (2.0 * flank + POP_UP_WEDGE_CROWN_M - x) / flank
    } else {
        0.0
    };
    let amp = 0.6 + 0.4 * fault_hash(seed, 281, cell as i64);
    let mean = POP_UP_WEDGE_HEIGHT_M * (flank + POP_UP_WEDGE_CROWN_M) / POP_UP_WEDGE_SPACING_M;
    let core = 0.5 + 0.5 * main_phase.sin().abs();
    ((POP_UP_WEDGE_HEIGHT_M * amp * unit - mean) * core).clamp(-POP_UP_WEDGE_MAX_M, POP_UP_WEDGE_MAX_M)
}

/// Pop-up wedge switch; off by default. Set once at startup
/// (`--tilted-pop-up-wedge`) before any chunk generates. Off leaves terrain
/// byte-identical (gates 736/737, no new gate).
static POP_UP_WEDGE_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add conjugate back-thrust pop-up wedges to the tilted beds (startup only).
pub fn set_tilted_pop_up_wedge(on: bool) {
    POP_UP_WEDGE_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn pop_up_wedge_enabled() -> bool {
    POP_UP_WEDGE_FORCE.with(|f| f.get()).unwrap_or_else(|| POP_UP_WEDGE_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the pop-up wedge switch on this thread.
    static POP_UP_WEDGE_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with pop-up wedges forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_pop_up_wedge<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = POP_UP_WEDGE_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    POP_UP_WEDGE_FORCE.with(|c| c.set(prev));
    out
}

/// Wavelength of the crestal graben pattern along `b`, metres.
const CRESTAL_GRABEN_WAVELENGTH_M: f64 = 320.0;
/// Fraction of each wavelength taken by one steep bounding scarp.
const CRESTAL_GRABEN_SCARP_FRACTION: f64 = 0.1;
/// Fraction of each wavelength taken by the flat graben floor.
const CRESTAL_GRABEN_FLOOR_FRACTION: f64 = 0.2;
/// Bound on the crestal graben lift magnitude, metres.
const CRESTAL_GRABEN_MAX_M: f64 = 28.0;

/// `--tilted-crestal-grabens`: outer-arc extension on fold crests. Along the
/// strike-transverse axis `b`, each 320 m wavelength holds one graben: a
/// steep scarp (10% of the period) drops to a flat floor, and a second scarp
/// climbs back out. The mean drop is removed so the lift is centred; it is
/// weighted by `|sin(main_phase)|` so grabens concentrate on crests (and
/// trough hinges) and fade on the limbs. Pure in seed and position; clamped
/// to +/-28 m. `_a` is unused; kept so the call matches the other fold terms.
fn crestal_grabens(seed: u32, _a: DVec3, b: DVec3, p: DVec3, main_phase: f64) -> f64 {
    let v = p.dot(b);
    if !v.is_finite() || !main_phase.is_finite() { return 0.0; }
    let offset = fault_hash(seed, 260, 0);
    let t = (v / CRESTAL_GRABEN_WAVELENGTH_M + offset).rem_euclid(1.0);
    let s = CRESTAL_GRABEN_SCARP_FRACTION;
    let floor = CRESTAL_GRABEN_FLOOR_FRACTION;
    // Graben depth profile in [0, 1]: down scarp, floor, up scarp, centred
    // in the period; zero at both ends so the profile is continuous.
    let start = 0.5 - 0.5 * floor - s;
    let depth = ((t - start) / s).clamp(0.0, 1.0).min(((start + 2.0 * s + floor) - t) / s).clamp(0.0, 1.0);
    let mean = floor + s;
    let crest = main_phase.sin().abs();
    ((mean - depth) * CRESTAL_GRABEN_MAX_M * crest).clamp(-CRESTAL_GRABEN_MAX_M, CRESTAL_GRABEN_MAX_M)
}

/// Crestal graben switch; off by default. Set once at startup
/// (`--tilted-crestal-grabens`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate).
static CRESTAL_GRABENS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add outer-arc crestal grabens to the tilted beds (startup only).
pub fn set_tilted_crestal_grabens(on: bool) {
    CRESTAL_GRABENS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the startup crestal graben switch is on (ignores probe overrides).
pub fn tilted_crestal_grabens_on() -> bool {
    CRESTAL_GRABENS_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn crestal_grabens_enabled() -> bool {
    CRESTAL_GRABENS_FORCE
        .with(|f| f.get())
        .unwrap_or_else(|| CRESTAL_GRABENS_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the crestal graben switch on this thread.
    static CRESTAL_GRABENS_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with crestal grabens forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_crestal_grabens<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = CRESTAL_GRABENS_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    CRESTAL_GRABENS_FORCE.with(|c| c.set(prev));
    out
}

/// Dip-axis spacing of the stacked duplex horses, metres.
const DUPLEX_HORSE_SPACING_M: f64 = 260.0;
/// Fraction of each spacing taken by the steep leading ramp of a horse.
const DUPLEX_HORSE_RAMP_FRACTION: f64 = 0.25;
/// Along-strike wavelength of the horse throw modulation, metres.
const DUPLEX_HORSE_STRIKE_M: f64 = 1150.0;
/// Bound on the duplex horse lift magnitude, metres.
const DUPLEX_HORSE_MAX_M: f64 = 40.0;

/// `--tilted-duplex-horses`: an imbricate thrust duplex. Along the dip axis
/// `a`, each 260 m spacing holds one horse: a steep leading ramp (25% of the
/// spacing) lifts the beds, and a gentle back-limb lets them down to the next
/// horse, so a belt repeats steep beds and scarps. Each horse gets a seeded
/// throw in [0.5, 1], and the throw is modulated along the strike axis `b`
/// so duplexes die out and reappear along a range. Mean lift is removed per
/// horse so the term is centred. Pure in seed and position; clamped to
/// +/-40 m.
fn duplex_horses(seed: u32, a: DVec3, b: DVec3, p: DVec3) -> f64 {
    let (u, v) = (p.dot(a), p.dot(b));
    if !u.is_finite() || !v.is_finite() { return 0.0; }
    let offset = fault_hash(seed, 270, 0);
    let x = u / DUPLEX_HORSE_SPACING_M + offset;
    let cell = x.floor();
    let t = x - cell;
    // Seeded per-horse throw in [0.5, 1]; the cell index is bounded.
    let cell_id = cell.clamp(-1.0e15, 1.0e15) as i64;
    let throw = 0.5 + 0.5 * fault_hash(seed, 271, cell_id);
    let f = DUPLEX_HORSE_RAMP_FRACTION;
    // Horse profile in [0, 1]: steep rise, slow fall, zero at both ends so it
    // is continuous across horse boundaries; its mean over a period is 0.5.
    let shape = if t < f { t / f } else { (1.0 - t) / (1.0 - f) };
    let strike_phase = v / DUPLEX_HORSE_STRIKE_M + 6.283_185_307 * fault_hash(seed, 272, 0);
    let strike = 0.5 + 0.5 * strike_phase.sin();
    ((shape - 0.5) * 2.0 * DUPLEX_HORSE_MAX_M * throw * strike).clamp(-DUPLEX_HORSE_MAX_M, DUPLEX_HORSE_MAX_M)
}

/// Duplex horse switch; off by default. Set once at startup
/// (`--tilted-duplex-horses`) before any chunk generates. Off leaves terrain
/// byte-identical (gates 736/737, no new gate).
static DUPLEX_HORSES_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add imbricate thrust-duplex horses to the tilted beds (startup only).
pub fn set_tilted_duplex_horses(on: bool) {
    DUPLEX_HORSES_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup duplex horse switch as set by `--tilted-duplex-horses`, for run
/// labels in measurement output (ignores the probe-only thread override).
pub fn tilted_duplex_horses_on() -> bool {
    DUPLEX_HORSES_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn duplex_horses_enabled() -> bool {
    DUPLEX_HORSES_FORCE
        .with(|f| f.get())
        .unwrap_or_else(|| DUPLEX_HORSES_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the duplex horse switch on this thread.
    static DUPLEX_HORSES_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with duplex horses forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_duplex_horses<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = DUPLEX_HORSES_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    DUPLEX_HORSES_FORCE.with(|c| c.set(prev));
    out
}

/// Mean spacing of the strike-parallel listric normal faults, metres.
const LISTRIC_SPACING_M: f64 = 420.0;
/// Seeded shift of each listric fault from its nominal position, metres.
const LISTRIC_JITTER_M: f64 = 120.0;
/// Hanging-wall rollover decay length away from the fault, metres.
const LISTRIC_DECAY_M: f64 = 180.0;
/// Largest listric throw at the fault plane, metres.
const LISTRIC_THROW_MAX_M: f64 = 55.0;
/// Along-strike wavelength over which each listric fault grows and dies out.
const LISTRIC_STRIKE_M: f64 = 900.0;

/// `--tilted-listric-rollover`: strike-parallel normal faults about 420 m
/// apart along the dip axis `a`. Just past each fault the hanging wall drops
/// by a seeded throw (up to 55 m) and rotates back up with `exp(-d / 180)`,
/// so each block is an asymmetric half-graben: a steep scarp at the fault and
/// a long rollover bench behind it. The throw fades along strike (`b`). Pure
/// in seed and position; bounded to 55 m in magnitude.
fn listric_rollover(seed: u32, a: DVec3, b: DVec3, p: DVec3) -> f64 {
    let u = p.dot(a);
    let v = p.dot(b);
    if !u.is_finite() || !v.is_finite() { return 0.0; }
    let fault = |k: i64| k as f64 * LISTRIC_SPACING_M + (fault_hash(seed, 230, k) * 2.0 - 1.0) * LISTRIC_JITTER_M;
    // Block k lies between fault k and fault k+1; jitter < spacing/2 keeps
    // faults ordered, so one correction step each way suffices.
    let mut k = (u / LISTRIC_SPACING_M).floor() as i64;
    if u < fault(k) { k -= 1; }
    if u >= fault(k + 1) { k += 1; }
    let d = (u - fault(k)).max(0.0);
    let phase = fault_hash(seed, 232, k) * std::f64::consts::TAU;
    let strike = 0.5 + 0.5 * (v / LISTRIC_STRIKE_M + phase).sin();
    let throw = LISTRIC_THROW_MAX_M * (0.4 + 0.6 * fault_hash(seed, 231, k)) * strike;
    (-throw * (-d / LISTRIC_DECAY_M).exp()).clamp(-LISTRIC_THROW_MAX_M, 0.0)
}

/// Listric rollover switch; off by default. Set once at startup
/// (`--tilted-listric-rollover`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate).
static LISTRIC_ROLLOVER_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Drop the tilted beds into listric rollover blocks (startup only).
pub fn set_tilted_listric_rollover(on: bool) {
    LISTRIC_ROLLOVER_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn listric_rollover_enabled() -> bool {
    LISTRIC_ROLLOVER_FORCE.with(|f| f.get()).unwrap_or_else(|| LISTRIC_ROLLOVER_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the listric rollover switch on this thread.
    static LISTRIC_ROLLOVER_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with listric rollover forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_listric_rollover<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = LISTRIC_ROLLOVER_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    LISTRIC_ROLLOVER_FORCE.with(|c| c.set(prev));
    out
}

/// Dip-axis spacing of the half-graben rollover faults, metres.
const ROLLOVER_SPACING_M: f64 = 220.0;
/// Seeded shift of each rollover fault from its nominal position, metres.
const ROLLOVER_JITTER_M: f64 = 35.0;
/// Narrowest and widest hanging-wall rollover zone, metres.
const ROLLOVER_ZONE_MIN_M: f64 = 18.0;
const ROLLOVER_ZONE_MAX_M: f64 = 32.0;
/// Smallest and largest bed throw at the fault plane, metres.
const ROLLOVER_THROW_MIN_M: f64 = 4.0;
const ROLLOVER_THROW_MAX_M: f64 = 7.5;

/// `--tilted-rollover-faults`: short normal faults about 220 m apart along
/// the dip axis `a`. Just past each fault the hanging wall drops by a seeded
/// 4.0 to 7.5 m throw that rolls back over an 18 to 32 m zone, so beds dip
/// steeply toward the fault plane and flatten behind it. The footwall side
/// keeps a quarter-width shoulder (asymmetric). Pure in seed and position;
/// bounded to 7.5 m in magnitude.
fn rollover_fault_throw(seed: u32, a: DVec3, b: DVec3, p: DVec3) -> f64 {
    let u = p.dot(a);
    let v = p.dot(b);
    if !u.is_finite() || !v.is_finite() { return 0.0; }
    let fault = |k: i64| k as f64 * ROLLOVER_SPACING_M + (fault_hash(seed, 320, k) * 2.0 - 1.0) * ROLLOVER_JITTER_M;
    // Jitter < spacing/2 keeps faults ordered; one correction each way.
    let mut k = (u / ROLLOVER_SPACING_M).floor() as i64;
    if u < fault(k) { k -= 1; }
    if u >= fault(k + 1) { k += 1; }
    let zone = |k: i64| ROLLOVER_ZONE_MIN_M + (ROLLOVER_ZONE_MAX_M - ROLLOVER_ZONE_MIN_M) * fault_hash(seed, 321, k);
    let throw = |k: i64| {
        let strike = 0.75 + 0.25 * (v / 640.0 + fault_hash(seed, 323, k) * std::f64::consts::TAU).sin();
        (ROLLOVER_THROW_MIN_M + (ROLLOVER_THROW_MAX_M - ROLLOVER_THROW_MIN_M) * fault_hash(seed, 322, k)) * strike
    };
    // Hanging wall of fault k: drop that recovers over its rollover zone.
    let d = (u - fault(k)).max(0.0);
    let hanging = -throw(k) * (1.0 - smooth(0.0, zone(k), d));
    // Footwall shoulder of fault k+1: short rise toward the next plane.
    let e = (fault(k + 1) - u).max(0.0);
    let shoulder_w = 0.25 * zone(k + 1);
    let shoulder = 0.3 * throw(k + 1) * (1.0 - smooth(0.0, shoulder_w, e));
    (hanging + shoulder).clamp(-ROLLOVER_THROW_MAX_M, ROLLOVER_THROW_MAX_M)
}

/// Rollover fault switch; off by default. Set once at startup
/// (`--tilted-rollover-faults`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate).
static ROLLOVER_FAULTS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add half-graben rollover faults to tilted strata (startup only).
pub fn set_tilted_rollover_faults(on: bool) {
    ROLLOVER_FAULTS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup rollover fault switch as set by `--tilted-rollover-faults`.
pub fn tilted_rollover_faults_on() -> bool {
    ROLLOVER_FAULTS_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn rollover_faults_enabled() -> bool {
    ROLLOVER_FAULTS_FORCE.with(|f| f.get()).unwrap_or_else(|| ROLLOVER_FAULTS_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the rollover fault switch on this thread.
    static ROLLOVER_FAULTS_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with rollover faults forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_rollover_faults<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = ROLLOVER_FAULTS_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    ROLLOVER_FAULTS_FORCE.with(|c| c.set(prev));
    out
}

/// Window cell size along the dip axis and along strike, metres.
const THRUST_WINDOW_CELL_A_M: f64 = 900.0;
const THRUST_WINDOW_CELL_B_M: f64 = 1300.0;
/// Share of cells that hold an erosion window.
const THRUST_WINDOW_CHANCE: f64 = 0.45;
/// Smallest and largest window radius before the hinge, metres.
const THRUST_WINDOW_RADIUS_MIN_M: f64 = 110.0;
const THRUST_WINDOW_RADIUS_MAX_M: f64 = 240.0;
/// Width of the perimeter hinge around each window, metres.
const THRUST_WINDOW_HINGE_M: f64 = 22.0;
/// Smallest and largest structural drop inside a window, metres.
const THRUST_WINDOW_DROP_MIN_M: f64 = 24.0;
const THRUST_WINDOW_DROP_MAX_M: f64 = 48.0;
/// Structural height above which a window can open (fold culminations).
const THRUST_WINDOW_BASE_M: f64 = 160.0;

/// `--tilted-thrust-window`: seeded elliptical erosion windows through the
/// hanging wall at fold culminations. Inside a window (one per cell at most,
/// 45% of cells) the structural height steps down by a seeded 24 to 48 m,
/// recovering over a 22 m perimeter hinge, so footwall beds outcrop inside
/// the breached sheet behind a sharp riser. Only where `base` exceeds 160 m,
/// faded over one hinge width of structural height. Pure in seed and
/// position; bounded to 48 m.
fn thrust_window_offset(seed: u32, a: DVec3, b: DVec3, p: DVec3, base: f64) -> f64 {
    let u = p.dot(a);
    let v = p.dot(b);
    if !u.is_finite() || !v.is_finite() || !base.is_finite() || base <= THRUST_WINDOW_BASE_M { return 0.0; }
    let culmination = smooth(THRUST_WINDOW_BASE_M, THRUST_WINDOW_BASE_M + THRUST_WINDOW_HINGE_M, base);
    let ci = (u / THRUST_WINDOW_CELL_A_M).floor() as i64;
    let cj = (v / THRUST_WINDOW_CELL_B_M).floor() as i64;
    let mut mask = 0.0_f64;
    let mut drop = 0.0_f64;
    // Windows stay inside their cell (radius + hinge < half cell), but test
    // neighbours so a jittered window never clips at a cell edge.
    for di in -1..=1_i64 {
        for dj in -1..=1_i64 {
            let (i, j) = (ci + di, cj + dj);
            let cell = i.wrapping_mul(0x0001_0000_0001) ^ j.wrapping_mul(0x2545_F491);
            if fault_hash(seed, 940, cell) >= THRUST_WINDOW_CHANCE { continue; }
            let r = THRUST_WINDOW_RADIUS_MIN_M + (THRUST_WINDOW_RADIUS_MAX_M - THRUST_WINDOW_RADIUS_MIN_M) * fault_hash(seed, 941, cell);
            let slack_a = (0.5 * THRUST_WINDOW_CELL_A_M - r - THRUST_WINDOW_HINGE_M).max(0.0);
            let slack_b = (0.5 * THRUST_WINDOW_CELL_B_M - 1.6 * r - THRUST_WINDOW_HINGE_M).max(0.0);
            let cu = (i as f64 + 0.5) * THRUST_WINDOW_CELL_A_M + (fault_hash(seed, 942, cell) * 2.0 - 1.0) * slack_a;
            let cv = (j as f64 + 0.5) * THRUST_WINDOW_CELL_B_M + (fault_hash(seed, 943, cell) * 2.0 - 1.0) * slack_b;
            // Elongated along strike, like windows in a breached anticline.
            let du = u - cu;
            let dv = (v - cv) / 1.6;
            let d = (du * du + dv * dv).sqrt();
            let m = 1.0 - smooth(r, r + THRUST_WINDOW_HINGE_M, d);
            if m > mask {
                mask = m;
                drop = THRUST_WINDOW_DROP_MIN_M + (THRUST_WINDOW_DROP_MAX_M - THRUST_WINDOW_DROP_MIN_M) * fault_hash(seed, 944, cell);
            }
        }
    }
    let out = (-drop * mask * culmination).clamp(-THRUST_WINDOW_DROP_MAX_M, 0.0);
    if out < -1.0 {
        THRUST_WINDOW_TALLY.with(|t| t.set(t.get().saturating_add(1)));
        THRUST_WINDOW_DEEPEST.with(|d| d.set(d.get().max(-out)));
    }
    out
}

/// Thrust-sheet erosion window switch; off by default. Set once at startup
/// (`--tilted-thrust-window`) before any chunk generates. Off leaves terrain
/// byte-identical (gates 736/737, no new gate).
static THRUST_WINDOW_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Open erosion windows through tilted thrust sheets (startup only).
pub fn set_tilted_thrust_window(on: bool) {
    THRUST_WINDOW_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup thrust window switch as set by `--tilted-thrust-window`.
pub fn tilted_thrust_window_on() -> bool {
    THRUST_WINDOW_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn thrust_window_enabled() -> bool {
    THRUST_WINDOW_FORCE.with(|f| f.get()).unwrap_or_else(|| THRUST_WINDOW_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the thrust window switch on this thread.
    static THRUST_WINDOW_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// Probe-only tally of fold evaluations stepped down by more than 1 m by a
    /// thrust window on this thread. Saturating; never read by generation.
    static THRUST_WINDOW_TALLY: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Probe-only deepest structural drop a window applied on this thread,
    /// metres (0..=48). Never read by generation.
    static THRUST_WINDOW_DEEPEST: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
}

/// Run `f` with thrust windows forced on or off on this thread only, then
/// restore the previous override. Returns `f`'s result, the number of fold
/// evaluations a window lowered by more than 1 m during it, and the deepest
/// such drop in metres. Callers must sample uncached columns.
pub(super) fn with_thrust_window<T>(on: bool, f: impl FnOnce() -> T) -> (T, u64, f64) {
    let prev = THRUST_WINDOW_FORCE.with(|c| c.replace(Some(on)));
    let prev_tally = THRUST_WINDOW_TALLY.with(|t| t.replace(0));
    let prev_deepest = THRUST_WINDOW_DEEPEST.with(|d| d.replace(0.0));
    let out = f();
    let count = THRUST_WINDOW_TALLY.with(|t| t.replace(prev_tally));
    let deepest = THRUST_WINDOW_DEEPEST.with(|d| d.replace(prev_deepest));
    THRUST_WINDOW_FORCE.with(|c| c.set(prev));
    (out, count, deepest)
}

/// Cell spacing of piercement domes in both body-plane axes, metres.
const PIERCEMENT_WAVELENGTH_M: f64 = 480.0;
/// Radial half-width of a dome, metres: full uplift inside, zero beyond twice.
const PIERCEMENT_HALF_WIDTH_M: f64 = 65.0;
/// Bound on the dome uplift, metres.
const PIERCEMENT_MAX_M: f64 = 55.0;

/// `--tilted-piercement-domes`: one seeded circular dome per 480 m cell (60%
/// of cells), centred with jitter that keeps it inside its cell. The beds lift
/// by a seeded 30 to 55 m over a cosine-squared profile of 65 m half-width, so
/// deeper beds outcrop in a ring and the flanks steepen into risers. Pure in
/// seed and position; bounded to `[0, 55]` m.
fn piercement_domes(seed: u32, p: DVec3) -> f64 {
    let (a, b) = (axis(seed, 5), axis(seed, 6));
    let u = p.dot(a);
    let v = p.dot(b);
    if !u.is_finite() || !v.is_finite() { return 0.0; }
    let lambda = PIERCEMENT_WAVELENGTH_M;
    let reach = 2.0 * PIERCEMENT_HALF_WIDTH_M;
    let ci = (u / lambda).floor() as i64;
    let cj = (v / lambda).floor() as i64;
    let mut lift = 0.0_f64;
    for di in -1..=1_i64 {
        for dj in -1..=1_i64 {
            let (i, j) = (ci + di, cj + dj);
            let cell = i.wrapping_mul(0x0001_0000_0001) ^ j.wrapping_mul(0x2545_F491);
            if fault_hash(seed, 980, cell) >= 0.6 { continue; }
            let slack = (0.5 * lambda - reach).max(0.0);
            let cu = (i as f64 + 0.5) * lambda + (fault_hash(seed, 981, cell) * 2.0 - 1.0) * slack;
            let cv = (j as f64 + 0.5) * lambda + (fault_hash(seed, 982, cell) * 2.0 - 1.0) * slack;
            let d = ((u - cu).powi(2) + (v - cv).powi(2)).sqrt();
            if d >= reach { continue; }
            let shape = (0.5 * std::f64::consts::PI * d / reach).cos().powi(2);
            let amp = 30.0 + 25.0 * fault_hash(seed, 983, cell);
            lift = lift.max(amp * shape);
        }
    }
    let lift = lift.clamp(0.0, PIERCEMENT_MAX_M);
    if lift > PIERCEMENT_TALLY_M {
        PIERCEMENT_TALLY.with(|t| t.set(t.get().saturating_add(1)));
    }
    lift
}

/// Uplift above which a fold evaluation counts as inside a dome (probe only).
const PIERCEMENT_TALLY_M: f64 = 1.0;

/// Piercement dome switch; off by default. Set once at startup
/// (`--tilted-piercement-domes`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate).
static PIERCEMENT_DOMES_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add seeded circular piercement-dome uplifts to tilted strata (startup only).
pub fn set_tilted_piercement_domes(on: bool) {
    PIERCEMENT_DOMES_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup piercement dome switch as set by `--tilted-piercement-domes`.
pub fn tilted_piercement_domes_on() -> bool {
    PIERCEMENT_DOMES_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn piercement_domes_enabled() -> bool {
    PIERCEMENT_FORCE.with(|f| f.get()).unwrap_or_else(|| PIERCEMENT_DOMES_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the piercement dome switch on this thread.
    static PIERCEMENT_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// Probe-only tally of fold evaluations lifted by more than 1 m by a dome
    /// on this thread. Saturating; never read by generation.
    static PIERCEMENT_TALLY: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// `with_piercement_domes` that also returns how many fold evaluations a dome
/// lifted by more than 1 m during `f`, so an A/B grid that misses every dome
/// reads 0 rather than a silent "identical". Callers must sample uncached columns.
pub(super) fn with_piercement_domes_tallied<T>(on: bool, f: impl FnOnce() -> T) -> (T, u64) {
    let prev_tally = PIERCEMENT_TALLY.with(|t| t.replace(0));
    let out = with_piercement_domes(on, f);
    let count = PIERCEMENT_TALLY.with(|t| t.replace(prev_tally));
    (out, count)
}

/// Run `f` with piercement domes forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_piercement_domes<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = PIERCEMENT_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    PIERCEMENT_FORCE.with(|c| c.set(prev));
    out
}

/// Cell spacing of rim-syncline structural highs, metres.
const RIM_SYNCLINE_CELL_M: f64 = 560.0;
/// Half width of the annular moat trough, metres.
const RIM_SYNCLINE_HALF_WIDTH_M: f64 = 48.0;
/// Bound on moat depth, metres (the term stays within `[-45, 0]`).
const RIM_SYNCLINE_MAX_M: f64 = 45.0;

/// `--tilted-rim-synclines`: one seeded structural high per 560 m cell (55%
/// of cells) in the main fold frame, ringed by an annular sink moat of seeded
/// 90-150 m radius and 20-45 m depth over a cosine-squared profile, so the
/// flanking beds steepen and deeper formations outcrop in the trough. Pure in
/// seed and position; bounded to `[-45, 0]` m.
fn rim_syncline_moats(seed: u32, a: DVec3, b: DVec3, p: DVec3) -> f64 {
    let u = p.dot(a);
    let v = p.dot(b);
    if !u.is_finite() || !v.is_finite() { return 0.0; }
    let lambda = RIM_SYNCLINE_CELL_M;
    let w = RIM_SYNCLINE_HALF_WIDTH_M;
    let ci = (u / lambda).floor() as i64;
    let cj = (v / lambda).floor() as i64;
    let mut sink = 0.0_f64;
    for di in -1..=1_i64 {
        for dj in -1..=1_i64 {
            let (i, j) = (ci + di, cj + dj);
            let cell = i.wrapping_mul(0x0001_0000_0001) ^ j.wrapping_mul(0x2545_F491);
            if fault_hash(seed, 990, cell) >= 0.55 { continue; }
            let radius = 90.0 + 60.0 * fault_hash(seed, 993, cell);
            let slack = (0.5 * lambda - radius - w).max(0.0);
            let cu = (i as f64 + 0.5) * lambda + (fault_hash(seed, 991, cell) * 2.0 - 1.0) * slack;
            let cv = (j as f64 + 0.5) * lambda + (fault_hash(seed, 992, cell) * 2.0 - 1.0) * slack;
            let d = ((u - cu).powi(2) + (v - cv).powi(2)).sqrt();
            let off = (d - radius).abs();
            if off >= w { continue; }
            let shape = (0.5 * std::f64::consts::PI * off / w).cos().powi(2);
            let depth = 20.0 + 25.0 * fault_hash(seed, 994, cell);
            sink = sink.max(depth * shape);
        }
    }
    -sink.clamp(0.0, RIM_SYNCLINE_MAX_M)
}

/// Rim-syncline moat switch; off by default. Set once at startup
/// (`--tilted-rim-synclines`) before any chunk generates. Off leaves terrain
/// byte-identical (gates 736/737, no new gate).
static RIM_SYNCLINES_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add seeded annular rim-syncline moats around structural highs (startup only).
pub fn set_tilted_rim_synclines(on: bool) {
    RIM_SYNCLINES_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup rim-syncline switch as set by `--tilted-rim-synclines`.
pub fn tilted_rim_synclines_on() -> bool {
    RIM_SYNCLINES_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn rim_synclines_enabled() -> bool {
    RIM_SYNCLINES_ON.load(std::sync::atomic::Ordering::Relaxed)
}

/// Bound on boudinage pinch-and-swell relief, metres (both signs).
const BOUDINAGE_MAX_M: f64 = 18.0;
/// Strike segment that holds one seeded lens wavelength, metres.
const BOUDINAGE_SEGMENT_M: f64 = 1100.0;
/// Lens wavelength bounds along strike, metres.
const BOUDINAGE_WAVE_MIN_M: f64 = 140.0;
const BOUDINAGE_WAVE_SPAN_M: f64 = 90.0;

/// `--tilted-boudinage-lenses`: pinch-and-swell of the competent beds along
/// strike `b`. Each strike segment draws a seeded wavelength (140-230 m),
/// phase and amplitude; the profile is a sharpened cosine so swells are broad
/// and pinches narrow. Weighted by limb dip `|cos(main_phase)|`, so steep
/// flanks show alternating fat and thin rock ribs while crests and troughs
/// stay untouched. Pure in seed and position; within +/-18 m.
fn boudinage_lenses(seed: u32, a: DVec3, b: DVec3, p: DVec3, main_phase: f64) -> f64 {
    let (u, v) = (p.dot(a), p.dot(b));
    if !u.is_finite() || !v.is_finite() || !main_phase.is_finite() { return 0.0; }
    let limb = main_phase.cos().abs();
    if limb <= 0.0 { return 0.0; }
    let seg = (v / BOUDINAGE_SEGMENT_M).floor() as i64;
    let wave = BOUDINAGE_WAVE_MIN_M + BOUDINAGE_WAVE_SPAN_M * fault_hash(seed, 2110, seg);
    let shift = std::f64::consts::TAU * fault_hash(seed, 2111, seg);
    let amp = BOUDINAGE_MAX_M * (0.55 + 0.45 * fault_hash(seed, 2112, seg));
    // Lenses lean slightly down-dip so neighbouring beds are not in lockstep.
    let t = std::f64::consts::TAU * (v / wave + u / (5.0 * wave)) + shift;
    let c = t.cos();
    // Sharpened profile: broad swells (+), narrow pinches (-), mean near zero.
    let shaped = c.signum() * c.abs().sqrt() * 0.9 + 0.1 * (2.0 * t).cos();
    // Fade at segment edges so seeded parameters never step the surface.
    let local = v / BOUDINAGE_SEGMENT_M - seg as f64;
    let edge = super::smooth(0.0, 0.12, local) * (1.0 - super::smooth(0.88, 1.0, local));
    (amp * shaped * limb * limb * edge).clamp(-BOUDINAGE_MAX_M, BOUDINAGE_MAX_M)
}

/// Boudinage lens switch; off by default. Set once at startup
/// (`--tilted-boudinage-lenses`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate); the 734 river solve
/// never reads `fold`.
static BOUDINAGE_LENSES_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add pinch-and-swell lenses to steep tilted-strata limbs (startup only).
pub fn set_tilted_boudinage_lenses(on: bool) {
    BOUDINAGE_LENSES_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup boudinage switch as set by `--tilted-boudinage-lenses`.
pub fn tilted_boudinage_lenses_on() -> bool {
    BOUDINAGE_LENSES_ON.load(std::sync::atomic::Ordering::Relaxed)
}

/// World system `tilted_boudinage_ledges` (assets/systems.ron, default off),
/// set when a world publishes its systems; ORed with the startup flag.
static BOUDINAGE_LEDGES_WORLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Set from the open world's `tilted_boudinage_ledges` system when it publishes.
pub fn set_tilted_boudinage_ledges(on: bool) {
    BOUDINAGE_LEDGES_WORLD.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn boudinage_lenses_enabled() -> bool {
    BOUDINAGE_LEDGES_FORCE.with(|f| f.get()).unwrap_or_else(|| {
        BOUDINAGE_LENSES_ON.load(std::sync::atomic::Ordering::Relaxed)
            || BOUDINAGE_LEDGES_WORLD.load(std::sync::atomic::Ordering::Relaxed)
    })
}

thread_local! {
    /// Probe-only override of the boudinage switch on this thread (A/B probes).
    static BOUDINAGE_LEDGES_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with boudinage ledges forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
#[allow(dead_code)]
pub(super) fn with_boudinage_ledges<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = BOUDINAGE_LEDGES_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    BOUDINAGE_LEDGES_FORCE.with(|c| c.set(prev));
    out
}

/// Bound on axial-plane cleavage step relief, metres (both signs).
const AXIAL_CLEAVAGE_MAX_M: f64 = 18.0;
/// Step wavelength across strike, metres.
const AXIAL_CLEAVAGE_WAVE_M: f64 = 22.0;
/// `|cos(main_phase)|` above which cleavage steps start.
const AXIAL_CLEAVAGE_BAND: f64 = 0.65;
/// Strike cell that holds one seeded step height and phase, metres.
const AXIAL_CLEAVAGE_CELL_M: f64 = 240.0;

/// `--tilted-axial-cleavage`: closely spaced cleavage planes parallel to the
/// fold axial plane break the beds into a staircase across strike `a`. The
/// profile is a sawtooth (flat tread, smoothstepped riser over the last 30%
/// of each 22 m wavelength), centred on zero, with seeded height and phase per
/// 240 m strike cell, faded at cell edges. Active only where
/// `|cos(main_phase)| > 0.65`. Pure in seed and position; within +/-18 m.
fn axial_cleavage_steps(seed: u32, a: DVec3, b: DVec3, p: DVec3, main_phase: f64) -> f64 {
    let (u, v) = (p.dot(a), p.dot(b));
    if !u.is_finite() || !v.is_finite() || !main_phase.is_finite() { return 0.0; }
    let band = main_phase.cos().abs();
    if band <= AXIAL_CLEAVAGE_BAND { return 0.0; }
    AXIAL_CLEAVAGE_TALLY.with(|c| c.set(c.get().saturating_add(1)));
    let weight = super::smooth(AXIAL_CLEAVAGE_BAND, AXIAL_CLEAVAGE_BAND + 0.15, band);
    let cell = (v / AXIAL_CLEAVAGE_CELL_M).floor() as i64;
    let height = 12.0 + 14.0 * fault_hash(seed, 2130, cell);
    let shift = fault_hash(seed, 2131, cell);
    let s = u / AXIAL_CLEAVAGE_WAVE_M + shift;
    let k = s.floor();
    let f = s - k;
    // Tread (-f) then riser back to zero: stair minus ramp lies in (-0.7, 0].
    let saw = super::smooth(0.7, 1.0, f) - f + 0.35;
    let local = v / AXIAL_CLEAVAGE_CELL_M - cell as f64;
    let edge = super::smooth(0.0, 0.15, local) * (1.0 - super::smooth(0.85, 1.0, local));
    (height * saw * weight * edge).clamp(-AXIAL_CLEAVAGE_MAX_M, AXIAL_CLEAVAGE_MAX_M)
}

/// Axial cleavage switch; off by default. Set once at startup
/// (`--tilted-axial-cleavage`) before any chunk generates. Off leaves terrain
/// byte-identical (gates 736/737, no new gate).
static AXIAL_CLEAVAGE_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add axial-plane cleavage step ledges to tilted strata (startup only).
pub fn set_tilted_axial_cleavage(on: bool) {
    AXIAL_CLEAVAGE_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup axial cleavage switch as set by `--tilted-axial-cleavage`.
pub fn tilted_axial_cleavage_on() -> bool {
    AXIAL_CLEAVAGE_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn axial_cleavage_enabled() -> bool {
    AXIAL_CLEAVAGE_FORCE.with(|f| f.get()).unwrap_or_else(|| AXIAL_CLEAVAGE_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the axial cleavage switch on this thread.
    static AXIAL_CLEAVAGE_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// Probe-only tally of fold evaluations inside the hinge band on this
    /// thread. Saturating; never read by generation.
    static AXIAL_CLEAVAGE_TALLY: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Run `f` with axial cleavage steps forced on or off on this thread only,
/// then restore the override; also returns the hinge-band evaluations during
/// `f`. Callers must sample uncached columns.
pub(super) fn with_axial_cleavage<T>(on: bool, f: impl FnOnce() -> T) -> (T, u64) {
    let prev_tally = AXIAL_CLEAVAGE_TALLY.with(|t| t.replace(0));
    let prev = AXIAL_CLEAVAGE_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    AXIAL_CLEAVAGE_FORCE.with(|c| c.set(prev));
    let count = AXIAL_CLEAVAGE_TALLY.with(|t| t.replace(prev_tally));
    (out, count)
}

/// Bound on cuesta bench relief, metres (both signs).
const CUESTA_MAX_M: f64 = 20.0;
/// `|cos(main_phase)|` window of moderate dip that carries benches.
const CUESTA_DIP_LO: f64 = 0.30;
const CUESTA_DIP_HI: f64 = 0.85;
/// Strike cell that holds one seeded bench height, spacing and phase, metres.
const CUESTA_CELL_M: f64 = 320.0;

/// `--tilted-cuesta-benches`: on moderate-dip flanks the resistant caprock
/// beds hold long gentle dip-slope treads (75% of each spacing) that end in a
/// short steep scarp riser (last 25%). The sawtooth faces the scarp up-dip:
/// its direction follows the sign of `cos(main_phase)`. Spacing 48-84 m,
/// height 10-22 m and phase are seeded per 320 m strike cell, faded at cell
/// edges and at the window edges of `|cos(main_phase)|` in 0.30..0.85.
/// Centred on zero; pure in seed and position; within +/-20 m.
fn cuesta_benches(seed: u32, a: DVec3, b: DVec3, p: DVec3, main_phase: f64) -> f64 {
    let (u, v) = (p.dot(a), p.dot(b));
    if !u.is_finite() || !v.is_finite() || !main_phase.is_finite() { return 0.0; }
    let c = main_phase.cos();
    let dip = c.abs();
    if dip <= CUESTA_DIP_LO || dip >= CUESTA_DIP_HI { return 0.0; }
    let window = super::smooth(CUESTA_DIP_LO, CUESTA_DIP_LO + 0.12, dip) * (1.0 - super::smooth(CUESTA_DIP_HI - 0.12, CUESTA_DIP_HI, dip));
    let cell = (v / CUESTA_CELL_M).floor() as i64;
    let height = 10.0 + 12.0 * fault_hash(seed, 2140, cell);
    let spacing = 48.0 + 36.0 * fault_hash(seed, 2141, cell);
    let shift = fault_hash(seed, 2142, cell);
    // Scarp faces up-dip: mirror the profile where the limb dips the other way.
    let along = if c >= 0.0 { u } else { -u };
    let s = along / spacing + shift;
    let f = s - s.floor();
    // Tread rises gently over 75%, riser drops steeply over the last 25%.
    let saw = if f < 0.75 { f / 0.75 } else { 1.0 - super::smooth(0.75, 1.0, f) } - 0.5;
    let local = v / CUESTA_CELL_M - cell as f64;
    let edge = super::smooth(0.0, 0.12, local) * (1.0 - super::smooth(0.88, 1.0, local));
    (height * saw * window * edge).clamp(-CUESTA_MAX_M, CUESTA_MAX_M)
}

/// Cuesta bench switch; off by default. Set once at startup
/// (`--tilted-cuesta-benches`) before any chunk generates. Off leaves terrain
/// byte-identical (gates 736/737, no new gate).
static CUESTA_BENCHES_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add cuesta scarp-and-dip benches to tilted strata (startup only).
pub fn set_tilted_cuesta_benches(on: bool) {
    CUESTA_BENCHES_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup cuesta bench switch as set by `--tilted-cuesta-benches`.
pub fn tilted_cuesta_benches_on() -> bool {
    CUESTA_BENCHES_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn cuesta_benches_enabled() -> bool {
    CUESTA_BENCHES_FORCE.with(|f| f.get()).unwrap_or_else(|| CUESTA_BENCHES_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the cuesta bench switch on this thread.
    static CUESTA_BENCHES_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with cuesta benches forced on or off on this thread only, then
/// restore the override. Callers must sample uncached columns.
#[allow(dead_code)]
pub(super) fn with_cuesta_benches<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = CUESTA_BENCHES_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    CUESTA_BENCHES_FORCE.with(|c| c.set(prev));
    out
}

/// Largest hogback ridge lift or drop, metres.
const HOGBACK_MAX_M: f64 = 36.0;
/// Bed-dip tangent where hogbacks begin (28 degrees).
const HOGBACK_DIP_TAN: f64 = 0.531_709;
/// Strike cell with its own ridge height, spacing and phase, metres.
const HOGBACK_CELL_M: f64 = 360.0;

/// Hogback ridges: where the beds dip more than 28 degrees a resistant bed
/// stands as a narrow ridge, a convex dip slope up to a sharp crest and a
/// short steep scarp down-dip of it. The dip is the tangential gradient of
/// the base fold harmonics. Height 18-36 m, spacing 60-110 m and phase are
/// seeded per 360 m strike cell and faded at cell edges and over the first
/// 0.08 of dip tangent past the threshold. Pure; within +/-36 m.
fn hogback_ridges(seed: u32, a: DVec3, b: DVec3, p: DVec3, main_phase: f64) -> f64 {
    let (u, v) = (p.dot(a), p.dot(b));
    if !u.is_finite() || !v.is_finite() || !main_phase.is_finite() { return 0.0; }
    let c = axis(seed, 3);
    let q = p.dot(b) / 270.0 + p.dot(c) / 390.0 + 2.0;
    let r = p.dot(c) / 61.0 - p.dot(a) / 83.0;
    let dphase = a / 610.0 + b * (1.3 / 940.0 * (p.dot(b) / 940.0).cos());
    let grad = dphase * (280.0 * main_phase.cos())
        + (b / 270.0 + c / 390.0) * (90.0 * q.cos())
        + (c / 61.0 - a / 83.0) * (14.0 * r.cos());
    let up = p.normalize_or_zero();
    let slope = (grad - up * grad.dot(up)).length();
    if !slope.is_finite() || slope <= HOGBACK_DIP_TAN { return 0.0; }
    let window = super::smooth(HOGBACK_DIP_TAN, HOGBACK_DIP_TAN + 0.08, slope);
    let cell = (v / HOGBACK_CELL_M).floor() as i64;
    let height = 18.0 + 18.0 * fault_hash(seed, 2170, cell);
    let spacing = 60.0 + 50.0 * fault_hash(seed, 2171, cell);
    let shift = fault_hash(seed, 2172, cell);
    // The scarp faces down the structural gradient of the main limb.
    let along = if main_phase.cos() >= 0.0 { u } else { -u };
    let s = along / spacing + shift;
    let f = s - s.floor();
    // Convex dip slope over 80% to a sharp crest, steep scarp over the last 20%.
    let ridge = if f < 0.8 { (f / 0.8) * (f / 0.8) } else { 1.0 - super::smooth(0.8, 1.0, f) };
    let local = v / HOGBACK_CELL_M - cell as f64;
    let edge = super::smooth(0.0, 0.12, local) * (1.0 - super::smooth(0.88, 1.0, local));
    (height * (2.0 * ridge - 1.0) * window * edge).clamp(-HOGBACK_MAX_M, HOGBACK_MAX_M)
}

/// Set from the open world's `tilted_hogback_ridges` system when it
/// publishes. Off (default) leaves gates 736/737 byte-identical.
static HOGBACK_RIDGES_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add hogback ridges to steep tilted strata (set when a world publishes).
pub fn set_hogback_ridges(on: bool) {
    HOGBACK_RIDGES_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Hogback ridge switch as last published.
pub fn hogback_ridges_enabled() -> bool {
    HOGBACK_RIDGES_ON.load(std::sync::atomic::Ordering::Relaxed)
}

/// Deepest structural drop inside a pull-apart basin, metres.
const PULL_APART_MAX_M: f64 = 45.0;
/// Strike cell holding at most one basin; basin length is 180-340 m in it.
const PULL_APART_STRIKE_CELL_M: f64 = 340.0;
/// Across-strike cell holding one seeded strike-slip trace, metres.
const PULL_APART_ACROSS_CELL_M: f64 = 600.0;
/// Width of the smooth basin walls, metres.
const PULL_APART_WALL_M: f64 = 28.0;

/// `--tilted-pull-apart-basins`: seeded releasing step-overs between
/// strike-slip traces drop the beds into rhomb-shaped basins. Each 340 m
/// strike cell by 600 m across-strike cell holds a basin with 55% chance:
/// length 180-340 m along strike, core half-width 30-60 m across, sheared
/// by up to 0.25 so the outline is a rhomb, depth 25-45 m, with 28 m smooth
/// walls. The footprint stays inside its cell, so the term is continuous.
/// Pure in seed and position; within -45..0 m.
fn pull_apart_basins(seed: u32, a: DVec3, b: DVec3, p: DVec3) -> f64 {
    let (u, v) = (p.dot(a), p.dot(b));
    if !u.is_finite() || !v.is_finite() { return 0.0; }
    let sc = (v / PULL_APART_STRIKE_CELL_M).floor();
    let ac = (u / PULL_APART_ACROSS_CELL_M).floor();
    let cell = (sc as i64).wrapping_mul(0x2545_F491) ^ (ac as i64).wrapping_mul(0x0001_0000_0001);
    if fault_hash(seed, 2150, cell) >= 0.55 { return 0.0; }
    let length = 180.0 + 160.0 * fault_hash(seed, 2151, cell);
    let half_core_v = (0.5 * length - PULL_APART_WALL_M).max(0.0);
    let half_core_u = 30.0 + 30.0 * fault_hash(seed, 2152, cell);
    let shear = 0.5 * (fault_hash(seed, 2153, cell) - 0.5);
    let depth = 25.0 + 20.0 * fault_hash(seed, 2154, cell);
    let vc = (sc + 0.5) * PULL_APART_STRIKE_CELL_M;
    let uc = (ac + 0.5) * PULL_APART_ACROSS_CELL_M + 200.0 * (fault_hash(seed, 2155, cell) - 0.5);
    let dv = (v - vc).abs();
    let du = (u - uc - shear * (v - vc)).abs();
    let wall_v = 1.0 - super::smooth(half_core_v, half_core_v + PULL_APART_WALL_M, dv);
    let wall_u = 1.0 - super::smooth(half_core_u, half_core_u + PULL_APART_WALL_M, du);
    (-depth * wall_v * wall_u).clamp(-PULL_APART_MAX_M, 0.0)
}

/// Pull-apart basin switch; off by default. Set once at startup
/// (`--tilted-pull-apart-basins`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate).
static PULL_APART_BASINS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add pull-apart basins to tilted strata (startup only).
pub fn set_tilted_pull_apart_basins(on: bool) {
    PULL_APART_BASINS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup pull-apart basin switch as set by `--tilted-pull-apart-basins`.
pub fn tilted_pull_apart_basins_on() -> bool {
    PULL_APART_BASINS_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn pull_apart_basins_enabled() -> bool {
    PULL_APART_BASINS_FORCE.with(|f| f.get()).unwrap_or_else(|| PULL_APART_BASINS_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the pull-apart basin switch on this thread.
    static PULL_APART_BASINS_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with pull-apart basins forced on or off on this thread only, then
/// restore the override. Callers must sample uncached columns.
#[allow(dead_code)]
pub(super) fn with_pull_apart_basins<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = PULL_APART_BASINS_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    PULL_APART_BASINS_FORCE.with(|c| c.set(prev));
    out
}

/// Bound on restraining-bend push-up lift, metres.
const PUSHUP_MAX_M: f64 = 40.0;
/// Strike cell holding at most one push-up; ridge length is 160-300 m in it.
const PUSHUP_STRIKE_CELL_M: f64 = 380.0;
/// Across-strike cell holding one seeded strike-slip trace, metres.
const PUSHUP_ACROSS_CELL_M: f64 = 640.0;
/// Width of the smooth push-up flanks, metres.
const PUSHUP_FLANK_M: f64 = 24.0;

/// `--tilted-restraining-pushups`: seeded compressional step-overs between
/// strike-slip traces squeeze the beds up into lozenge-shaped ridges, the
/// counterpart of pull-apart basins. Each 380 m strike cell by 640 m
/// across-strike cell (offset half a cell from the basin grid) holds a
/// push-up with 45% chance: length 160-300 m along strike, core half-width
/// 20-45 m across, sheared by up to 0.3, lift 18-40 m with a rounded crest
/// and 24 m smooth flanks. The footprint stays inside its cell, so the term
/// is continuous. Pure in seed and position; within 0..40 m.
fn restraining_bend_pushups(seed: u32, a: DVec3, b: DVec3, p: DVec3) -> f64 {
    let (u, v) = (p.dot(a) + 0.5 * PUSHUP_ACROSS_CELL_M, p.dot(b) + 0.5 * PUSHUP_STRIKE_CELL_M);
    if !u.is_finite() || !v.is_finite() { return 0.0; }
    let sc = (v / PUSHUP_STRIKE_CELL_M).floor();
    let ac = (u / PUSHUP_ACROSS_CELL_M).floor();
    let cell = (sc as i64).wrapping_mul(0x2545_F491) ^ (ac as i64).wrapping_mul(0x0001_0000_0001);
    if fault_hash(seed, 4710, cell) >= 0.45 { return 0.0; }
    let length = 160.0 + 140.0 * fault_hash(seed, 4711, cell);
    let half_core_v = (0.5 * length - PUSHUP_FLANK_M).max(0.0);
    let half_core_u = 20.0 + 25.0 * fault_hash(seed, 4712, cell);
    let shear = 0.6 * (fault_hash(seed, 4713, cell) - 0.5);
    let lift = 18.0 + 22.0 * fault_hash(seed, 4714, cell);
    let vc = (sc + 0.5) * PUSHUP_STRIKE_CELL_M;
    let uc = (ac + 0.5) * PUSHUP_ACROSS_CELL_M + 220.0 * (fault_hash(seed, 4715, cell) - 0.5);
    let dv = (v - vc).abs();
    let du = (u - uc - shear * (v - vc)).abs();
    let flank_v = 1.0 - super::smooth(half_core_v, half_core_v + PUSHUP_FLANK_M, dv);
    let flank_u = 1.0 - super::smooth(half_core_u, half_core_u + PUSHUP_FLANK_M, du);
    // Rounded crest: the core rises gently to its centre line.
    let crest = 0.8 + 0.2 * (1.0 - (du / (half_core_u + PUSHUP_FLANK_M)).min(1.0));
    (lift * crest * flank_v * flank_u).clamp(0.0, PUSHUP_MAX_M)
}

/// Spacing of flexural-slip bedding planes across the fold axis, metres.
const FLEX_SLIP_SPACING_M: f64 = 54.0;
/// Largest bedding-plane slip, metres (quantized in 6 m levels).
const FLEX_SLIP_MAX_M: f64 = 12.0;
/// Width of the riser ramp at each bedding plane, metres (keeps it continuous).
const FLEX_SLIP_RAMP_M: f64 = 3.0;

/// `--tilted-flexural-slip-steps`: beds slide past each other on fold limbs.
/// Bedding planes every 54 m across the axis (gently swept along strike by
/// `b`) carry a seeded slip quantized to -12, -6, 0, 6 or 12 m; a 3 m ramp
/// joins neighbouring slips so the term stays continuous. The slip is
/// weighted by limb dip `|cos(main_phase)|^1.5`, so crests (cos near 0) stay
/// intact while steep flanks form distinct risers. Pure in seed and
/// position; within +/-12 m.
fn flexural_slip_steps(seed: u32, a: DVec3, b: DVec3, p: DVec3, main_phase: f64) -> f64 {
    let u = p.dot(a) + 18.0 * (p.dot(b) / 730.0).sin();
    if !u.is_finite() || !main_phase.is_finite() { return 0.0; }
    let cell = (u / FLEX_SLIP_SPACING_M).floor();
    let slip = |c: f64| -> f64 {
        let level = (fault_hash(seed, 4810, c as i64) * 5.0).floor().clamp(0.0, 4.0);
        (level - 2.0) * 0.5 * FLEX_SLIP_MAX_M
    };
    let (prev, cur) = (slip(cell - 1.0), slip(cell));
    let t = super::smooth(0.0, FLEX_SLIP_RAMP_M, u - cell * FLEX_SLIP_SPACING_M);
    let weight = main_phase.cos().abs().powf(1.5);
    ((prev + (cur - prev) * t) * weight).clamp(-FLEX_SLIP_MAX_M, FLEX_SLIP_MAX_M)
}

/// Flexural-slip bedding-plane step switch; off by default. Set once at
/// startup (`--tilted-flexural-slip-steps`) before any chunk generates. Off
/// leaves terrain byte-identical (gates 736/737, no new gate).
static FLEXURAL_SLIP_STEPS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add flexural-slip bedding-plane steps to tilted strata (startup only).
pub fn set_tilted_flexural_slip_steps(on: bool) {
    FLEXURAL_SLIP_STEPS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup switch as set by `--tilted-flexural-slip-steps`.
pub fn tilted_flexural_slip_steps_on() -> bool {
    FLEXURAL_SLIP_STEPS_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn flexural_slip_steps_enabled() -> bool {
    FLEXURAL_SLIP_STEPS_ON.load(std::sync::atomic::Ordering::Relaxed)
}

/// Restraining-bend push-up switch; off by default. Set once at startup
/// (`--tilted-restraining-pushups`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate).
static RESTRAINING_PUSHUPS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add restraining-bend push-ups to tilted strata (startup only).
pub fn set_tilted_restraining_pushups(on: bool) {
    RESTRAINING_PUSHUPS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup push-up switch as set by `--tilted-restraining-pushups`.
pub fn tilted_restraining_pushups_on() -> bool {
    RESTRAINING_PUSHUPS_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn restraining_pushups_enabled() -> bool {
    RESTRAINING_PUSHUPS_FORCE.with(|f| f.get()).unwrap_or_else(|| RESTRAINING_PUSHUPS_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the push-up switch on this thread (A/B probes).
    static RESTRAINING_PUSHUPS_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with restraining-bend push-ups forced on or off on this thread
/// only, then restore the override. Callers must sample uncached columns.
pub(super) fn with_restraining_pushups<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = RESTRAINING_PUSHUPS_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    RESTRAINING_PUSHUPS_FORCE.with(|c| c.set(prev));
    out
}

/// Mean across-strike spacing of horst-and-graben fault walls, metres.
const HORST_GRABEN_CELL_M: f64 = 250.0;
/// Seeded shift of each fault wall, metres, so strips run 180-320 m wide.
const HORST_GRABEN_JITTER_M: f64 = 35.0;
/// Bound on horst-and-graben throw, metres (both signs).
const HORST_GRABEN_MAX_M: f64 = 36.0;

/// Across-strike position of fault wall `k`, metres.
fn horst_graben_wall(seed: u32, k: i64) -> f64 {
    k as f64 * HORST_GRABEN_CELL_M + HORST_GRABEN_JITTER_M * (2.0 * fault_hash(seed, 2160, k) - 1.0)
}

/// Throw of strip `j`: even strips are horsts, odd strips grabens, 18-36 m.
fn horst_graben_throw(seed: u32, j: i64) -> f64 {
    let size = 18.0 + 18.0 * fault_hash(seed, 2161, j);
    if j.rem_euclid(2) == 0 { size } else { -size }
}

/// `--tilted-horst-graben`: conjugate high-angle normal faults cut the
/// structural surface into strike-parallel strips 180-320 m wide that
/// alternate between raised horsts and dropped grabens of 18-36 m, joined by
/// 6-10 m smooth fault-wall ramps, so dip slopes break into flat-topped
/// blocks with risers across the beds. Strips are wider than any ramp, so
/// the term is continuous. Pure in seed and position; within -36..36 m.
fn horst_graben_steps(seed: u32, a: DVec3, _b: DVec3, p: DVec3) -> f64 {
    let u = p.dot(a);
    if !u.is_finite() { return 0.0; }
    let k = (u / HORST_GRABEN_CELL_M).floor() as i64;
    let wall_k = horst_graben_wall(seed, k);
    let j = if u < wall_k {
        k - 1
    } else if u >= horst_graben_wall(seed, k + 1) {
        k + 1
    } else {
        k
    };
    let (left, right) = (horst_graben_wall(seed, j), horst_graben_wall(seed, j + 1));
    let (wall_index, lo, hi) = if u - left < right - u { (j, j - 1, j) } else { (j + 1, j, j + 1) };
    let wall = horst_graben_wall(seed, wall_index);
    let half_ramp = 0.5 * (6.0 + 4.0 * fault_hash(seed, 2162, wall_index));
    let (t_lo, t_hi) = (horst_graben_throw(seed, lo), horst_graben_throw(seed, hi));
    let blend = super::smooth(wall - half_ramp, wall + half_ramp, u);
    (t_lo + (t_hi - t_lo) * blend).clamp(-HORST_GRABEN_MAX_M, HORST_GRABEN_MAX_M)
}

/// Horst-and-graben switch; off by default. Set once at startup
/// (`--tilted-horst-graben`) before any chunk generates. Off leaves terrain
/// byte-identical (gates 736/737, no new gate).
static HORST_GRABEN_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add horst-and-graben fault steps to tilted strata (startup only).
pub fn set_tilted_horst_graben(on: bool) {
    HORST_GRABEN_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup horst-and-graben switch as set by `--tilted-horst-graben`.
pub fn tilted_horst_graben_on() -> bool {
    HORST_GRABEN_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn horst_graben_enabled() -> bool {
    HORST_GRABEN_FORCE.with(|f| f.get()).unwrap_or_else(tilted_horst_graben_on)
}

thread_local! {
    /// Probe-only override of the horst-and-graben switch on this thread.
    static HORST_GRABEN_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Half-graben cell width across strike, metres (one tilted block).
const HALF_GRABEN_CELL_M: f64 = 360.0;
/// Largest half throw per block; a scarp drops at most twice this (26 m).
const HALF_GRABEN_HALF_THROW_M: f64 = 13.0;
/// Strike wavelength of the basin envelope, metres.
const HALF_GRABEN_STRIKE_M: f64 = 900.0;

/// Seeded half throw of block `k` at strike position `v`: the basin fades in
/// and out along strike so each half graben is a closed seeded basin.
fn half_graben_throw(seed: u32, k: i64, v: f64) -> f64 {
    let phase = 6.283 * fault_hash(seed, 2951, k);
    let env = 0.5 + 0.5 * (v / HALF_GRABEN_STRIKE_M + phase).sin();
    HALF_GRABEN_HALF_THROW_M * (0.5 + 0.5 * fault_hash(seed, 2952, k)) * env
}

/// `--tilted-half-graben-steps`: the dip axis is cut into ~360 m blocks by
/// one-sided border faults. Each block is a gentle hanging-wall ramp tilted
/// back toward its border fault (about 4 degrees), and each fault is a steep
/// scarp 14-28 m wide that drops up to 26 m onto the next ramp, so slopes are
/// asymmetric: steep risers on one side, long dip ramps on the other. The
/// scarp blends the two ramps, so the term is continuous. Pure in seed and
/// position; within -13..13 m.
fn half_graben_steps(seed: u32, a: DVec3, b: DVec3, p: DVec3) -> f64 {
    let (u, v) = (p.dot(a), p.dot(b));
    if !u.is_finite() || !v.is_finite() { return 0.0; }
    let bend = 0.15 * (v / 1400.0 + 6.283 * fault_hash(seed, 2953, 0)).sin();
    let s = u / HALF_GRABEN_CELL_M + bend + fault_hash(seed, 2954, 0);
    // Ramp of block `k` at local cell fraction `f`: low at its border fault
    // (f = 0), rising to the footwall crest at the next fault (f = 1).
    let ramp = |k: i64, f: f64| half_graben_throw(seed, k, v) * (2.0 * f - 1.0);
    let j = s.round();
    let e = s - j;
    let k = j as i64;
    let half_scarp = 0.5 * (14.0 + 14.0 * fault_hash(seed, 2955, k)) / HALF_GRABEN_CELL_M;
    let lift = if e.abs() < half_scarp {
        let (lo, hi) = (ramp(k - 1, 1.0 + e), ramp(k, e));
        lo + (hi - lo) * super::smooth(-half_scarp, half_scarp, e)
    } else {
        let cell = s.floor();
        ramp(cell as i64, s - cell)
    };
    lift.clamp(-HALF_GRABEN_HALF_THROW_M, HALF_GRABEN_HALF_THROW_M)
}

/// Half-graben switch; off by default. Set once at startup
/// (`--tilted-half-graben-steps`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate).
static HALF_GRABEN_STEPS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add half-graben tilt-block steps to tilted strata (startup only).
pub fn set_tilted_half_graben_steps(on: bool) {
    HALF_GRABEN_STEPS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup half-graben switch as set by `--tilted-half-graben-steps`
/// (ignores the probe-only thread override).
pub fn tilted_half_graben_steps_on() -> bool {
    HALF_GRABEN_STEPS_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn half_graben_steps_enabled() -> bool {
    HALF_GRABEN_FORCE.with(|f| f.get()).unwrap_or_else(tilted_half_graben_steps_on)
}

thread_local! {
    /// Probe-only override of the half-graben switch on this thread.
    static HALF_GRABEN_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with half-graben steps forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
#[allow(dead_code)]
pub(super) fn with_half_graben_steps<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = HALF_GRABEN_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    HALF_GRABEN_FORCE.with(|c| c.set(prev));
    out
}

/// Run `f` with horst-and-graben steps forced on or off on this thread only,
/// then restore the override. Callers must sample uncached columns.
#[allow(dead_code)]
pub(super) fn with_horst_graben<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = HORST_GRABEN_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    HORST_GRABEN_FORCE.with(|c| c.set(prev));
    out
}

/// Width of the triangle-zone foreland band across strike, metres.
const TRIANGLE_ZONE_BAND_M: f64 = 140.0;
/// Bound on triangle-zone relief, metres (both signs).
const TRIANGLE_ZONE_MAX_M: f64 = 28.0;
/// Strike segment length of one triangle-zone wedge, metres.
const TRIANGLE_ZONE_SEGMENT_M: f64 = 700.0;
/// Across-strike metres per radian of main fold phase (`p.dot(a) / 610`).
const TRIANGLE_ZONE_M_PER_RAD: f64 = 610.0;

/// `--tilted-triangle-zone`: in one seeded 140 m foreland band per main fold
/// cycle, a blind-thrust wedge lifts the beds gently from the foreland tip to a
/// crest near 70% of the band, then the opposing roof backthrust drops them
/// steeply into a shallow trough at the hinterland edge. Strike segments of
/// 700 m (70% present) taper to zero at their ends. Zero outside the band, so
/// the fold stays continuous. Pure in seed and position; bounded to +/-28 m.
fn triangle_zone_wedge(seed: u32, a: DVec3, b: DVec3, p: DVec3, main_phase: f64) -> f64 {
    let (u, v) = (p.dot(a), p.dot(b));
    if !u.is_finite() || !v.is_finite() || !main_phase.is_finite() { return 0.0; }
    let tau = std::f64::consts::TAU;
    let cycle = (main_phase / tau).floor();
    let k = cycle as i64;
    let centre = (cycle + 0.25 + 0.5 * fault_hash(seed, 1240, k)) * tau;
    let s = (main_phase - centre) * TRIANGLE_ZONE_M_PER_RAD;
    let half = 0.5 * TRIANGLE_ZONE_BAND_M;
    if s.abs() >= half { return 0.0; }
    let seg_f = v / TRIANGLE_ZONE_SEGMENT_M;
    let seg = seg_f.floor();
    let cell = k.wrapping_mul(0x0001_0000_0001) ^ (seg as i64).wrapping_mul(0x2545_F491);
    if fault_hash(seed, 1241, cell) >= 0.7 { return 0.0; }
    let along = (std::f64::consts::PI * (seg_f - seg)).sin().powi(2);
    let t = (s + half) / TRIANGLE_ZONE_BAND_M;
    // Asymmetric profile: long wedge ramp to the crest, short roof drop to a
    // trough of -0.35 at the hinterland edge, back to zero at the band edge.
    let crest = 0.7;
    let shape = if t < crest {
        super::smooth(0.0, crest, t)
    } else if t < 0.9 {
        1.0 - 1.35 * super::smooth(crest, 0.9, t)
    } else {
        -0.35 * (1.0 - super::smooth(0.9, 1.0, t))
    };
    let amp = 16.0 + 12.0 * fault_hash(seed, 1242, cell);
    let lift = (amp * along * shape).clamp(-TRIANGLE_ZONE_MAX_M, TRIANGLE_ZONE_MAX_M);
    if lift.abs() > TRIANGLE_ZONE_TALLY_M {
        TRIANGLE_ZONE_TALLY.with(|c| c.set(c.get().saturating_add(1)));
    }
    lift
}

/// Relief above which a fold evaluation counts as inside a wedge (probe only).
const TRIANGLE_ZONE_TALLY_M: f64 = 1.0;

/// Triangle-zone switch; off by default. Set once at startup
/// (`--tilted-triangle-zone`) before any chunk generates. Off leaves terrain
/// byte-identical (gates 736/737, no new gate).
static TRIANGLE_ZONE_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add seeded triangle-zone wedges to tilted strata (startup only).
pub fn set_tilted_triangle_zone(on: bool) {
    TRIANGLE_ZONE_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup triangle-zone switch as set by `--tilted-triangle-zone`.
pub fn tilted_triangle_zone_on() -> bool {
    TRIANGLE_ZONE_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn triangle_zone_enabled() -> bool {
    TRIANGLE_ZONE_FORCE.with(|f| f.get()).unwrap_or_else(|| TRIANGLE_ZONE_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the triangle-zone switch on this thread.
    static TRIANGLE_ZONE_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// Probe-only tally of fold evaluations moved by more than 1 m by a wedge
    /// on this thread. Saturating; never read by generation.
    static TRIANGLE_ZONE_TALLY: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Run `f` with triangle-zone wedges forced on or off on this thread only,
/// then restore the override; also returns the evaluations a wedge moved by
/// more than 1 m during `f`. Callers must sample uncached columns.
pub(super) fn with_triangle_zone_tallied<T>(on: bool, f: impl FnOnce() -> T) -> (T, u64) {
    let prev_tally = TRIANGLE_ZONE_TALLY.with(|t| t.replace(0));
    let prev = TRIANGLE_ZONE_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    TRIANGLE_ZONE_FORCE.with(|c| c.set(prev));
    let count = TRIANGLE_ZONE_TALLY.with(|t| t.replace(prev_tally));
    (out, count)
}

/// Bound on the fault-propagation forelimb shift, metres.
const FAULT_PROPAGATION_MAX_M: f64 = 24.0;
/// Sharpness of the forelimb `tanh` profile on the main harmonic.
const FAULT_PROPAGATION_SHARPNESS: f64 = 3.0;
/// Normalizes the peak of `tanh(3 s)/tanh(3) - s` (about 0.44) to about 1.
const FAULT_PROPAGATION_NORM: f64 = 2.25;
/// Shift above which a fold evaluation counts as steepened (probe only).
const FAULT_PROPAGATION_TALLY_M: f64 = 1.0;

/// `--tilted-fault-propagation-forelimb`: a fault tip propagating ahead of a
/// thrust tightens the forelimb of its fold. On the limb where the main
/// harmonic rises (`cos(main_phase) > 0`) the profile `sin` is pushed toward
/// `tanh(3 sin)`, steepening the limb around its inflection and flattening
/// toward the crest and trough. Zero where `sin` is 0 or +/-1 and faded in
/// over `cos` 0..0.3, so the fold stays continuous across limbs and cycles.
/// Amplitude 14-24 m seeded per fold cycle. Pure; bounded to +/-24 m.
fn fault_propagation_forelimb(seed: u32, _a: DVec3, _b: DVec3, _p: DVec3, main_phase: f64) -> f64 {
    if !main_phase.is_finite() { return 0.0; }
    let c = main_phase.cos();
    if c <= 0.0 { return 0.0; }
    let s = main_phase.sin();
    let k = FAULT_PROPAGATION_SHARPNESS;
    let profile = ((k * s).tanh() / k.tanh() - s) * FAULT_PROPAGATION_NORM;
    let cycle = (main_phase / std::f64::consts::TAU).floor() as i64;
    let amp = 14.0 + 10.0 * fault_hash(seed, 1250, cycle);
    let shift = (amp * super::smooth(0.0, 0.3, c) * profile).clamp(-FAULT_PROPAGATION_MAX_M, FAULT_PROPAGATION_MAX_M);
    FAULT_PROPAGATION_EVALS.with(|t| t.set(t.get().saturating_add(1)));
    FAULT_PROPAGATION_PEAK.with(|p| if shift.abs() > p.get() { p.set(shift.abs()) });
    if shift.abs() > FAULT_PROPAGATION_TALLY_M {
        FAULT_PROPAGATION_TALLY.with(|t| t.set(t.get().saturating_add(1)));
    }
    shift
}

/// Fault-propagation forelimb switch; off by default. Set once at startup
/// (`--tilted-fault-propagation-forelimb`) before any chunk generates. Off
/// leaves terrain byte-identical (gates 736/737, no new gate).
static FAULT_PROPAGATION_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Steepen tilted fold forelimbs (startup only).
pub fn set_tilted_fault_propagation_forelimb(on: bool) {
    FAULT_PROPAGATION_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup forelimb switch as set by `--tilted-fault-propagation-forelimb`.
pub fn tilted_fault_propagation_forelimb_on() -> bool {
    FAULT_PROPAGATION_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn fault_propagation_enabled() -> bool {
    FAULT_PROPAGATION_FORCE.with(|f| f.get()).unwrap_or_else(|| FAULT_PROPAGATION_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the forelimb switch on this thread.
    static FAULT_PROPAGATION_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// Probe-only tally of fold evaluations moved by more than 1 m by the
    /// forelimb term on this thread. Saturating; never read by generation.
    static FAULT_PROPAGATION_TALLY: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Probe-only count of forelimb term evaluations (any shift) on this thread.
    static FAULT_PROPAGATION_EVALS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Probe-only peak |shift| in metres on this thread.
    static FAULT_PROPAGATION_PEAK: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
}

/// Run `f` with the forelimb term forced on or off on this thread only, then
/// restore the override; also returns the evaluations it moved by more than
/// 1 m during `f`. Callers must sample uncached columns.
pub(super) fn with_fault_propagation_tallied<T>(on: bool, f: impl FnOnce() -> T) -> (T, u64) {
    let (out, count, _, _) = with_fault_propagation_measured(on, f);
    (out, count)
}

/// As `with_fault_propagation_tallied`, also returning every forelimb term
/// evaluation during `f` and the peak |shift| in metres (bounded by 24 m).
pub(super) fn with_fault_propagation_measured<T>(on: bool, f: impl FnOnce() -> T) -> (T, u64, u64, f64) {
    let prev_tally = FAULT_PROPAGATION_TALLY.with(|t| t.replace(0));
    let prev_evals = FAULT_PROPAGATION_EVALS.with(|t| t.replace(0));
    let prev_peak = FAULT_PROPAGATION_PEAK.with(|p| p.replace(0.0));
    let prev = FAULT_PROPAGATION_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    FAULT_PROPAGATION_FORCE.with(|c| c.set(prev));
    let count = FAULT_PROPAGATION_TALLY.with(|t| t.replace(prev_tally));
    let evals = FAULT_PROPAGATION_EVALS.with(|t| t.replace(prev_evals));
    let peak = FAULT_PROPAGATION_PEAK.with(|p| p.replace(prev_peak));
    (out, count, evals, peak)
}

/// Klippe cell spacing on the (`a`, `b`) plane, metres.
const KLIPPE_SPACING_M: f64 = 520.0;
/// Klippe outlier radius, metres.
const KLIPPE_RADIUS_M: f64 = 140.0;
/// Rim transition width inside the radius, metres.
const KLIPPE_RIM_M: f64 = 16.0;
/// Seeded centre jitter from the cell centre, metres; with the radius it
/// keeps every disc inside its own cell (100 + 140 < 260).
const KLIPPE_JITTER_M: f64 = 100.0;
/// Share of cells that hold an outlier.
const KLIPPE_OCCUPANCY: f64 = 0.4;
/// Lift range, metres.
const KLIPPE_MIN_M: f64 = 55.0;
const KLIPPE_MAX_M: f64 = 110.0;
/// Structural height above which outliers appear, metres; faded in over a
/// rim width so the term stays continuous.
const KLIPPE_CREST_M: f64 = 40.0;

/// `--tilted-klippe-outliers`: erosional remnants of a thrust sheet. On a
/// seeded 520 m grid some cells hold a 140 m disc lifted by 55-110 m, so an
/// isolated resistant cap bed stands over younger footwall strata. Only on
/// high crests (`base > 40` m, faded over 16 m); flat top, 16 m smoothstep rim.
/// Pure in seed and position; positive and bounded by 110 m.
fn klippe_outliers(seed: u32, a: DVec3, b: DVec3, p: DVec3, base: f64) -> f64 {
    let (u, v) = (p.dot(a), p.dot(b));
    if !u.is_finite() || !v.is_finite() || !base.is_finite() || base <= KLIPPE_CREST_M { return 0.0; }
    let (cu, cv) = ((u / KLIPPE_SPACING_M).floor(), (v / KLIPPE_SPACING_M).floor());
    let cell = (cu as i64).wrapping_mul(0x0001_0000_0001).wrapping_add(cv as i64);
    if fault_hash(seed, 1760, cell) >= KLIPPE_OCCUPANCY { return 0.0; }
    let ju = (fault_hash(seed, 1761, cell) * 2.0 - 1.0) * KLIPPE_JITTER_M;
    let jv = (fault_hash(seed, 1762, cell) * 2.0 - 1.0) * KLIPPE_JITTER_M;
    let du = u - (cu + 0.5) * KLIPPE_SPACING_M - ju;
    let dv = v - (cv + 0.5) * KLIPPE_SPACING_M - jv;
    let d = (du * du + dv * dv).sqrt();
    if d >= KLIPPE_RADIUS_M { return 0.0; }
    let rim = 1.0 - super::smooth(KLIPPE_RADIUS_M - KLIPPE_RIM_M, KLIPPE_RADIUS_M, d);
    let crest = super::smooth(KLIPPE_CREST_M, KLIPPE_CREST_M + KLIPPE_RIM_M, base);
    let height = KLIPPE_MIN_M + (KLIPPE_MAX_M - KLIPPE_MIN_M) * fault_hash(seed, 1763, cell);
    let lift = (height * rim * crest).clamp(0.0, KLIPPE_MAX_M);
    if lift > 1.0 {
        KLIPPE_OUTLIERS_TALLY.with(|t| t.set(t.get().saturating_add(1)));
    }
    lift
}

/// Klippe outlier switch; off by default. Set once at startup
/// (`--tilted-klippe-outliers`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate).
static KLIPPE_OUTLIERS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add klippe thrust outliers to tilted fold crests (startup only).
pub fn set_tilted_klippe_outliers(on: bool) {
    KLIPPE_OUTLIERS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup klippe switch as set by `--tilted-klippe-outliers`.
pub fn tilted_klippe_outliers_on() -> bool {
    KLIPPE_OUTLIERS_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn klippe_outliers_enabled() -> bool {
    KLIPPE_OUTLIERS_FORCE.with(|f| f.get()).unwrap_or_else(|| KLIPPE_OUTLIERS_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the klippe switch on this thread.
    static KLIPPE_OUTLIERS_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// Probe-only tally of fold evaluations lifted by more than 1 m by a
    /// klippe on this thread. Saturating; never read by generation.
    static KLIPPE_OUTLIERS_TALLY: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Run `f` with klippe outliers forced on or off on this thread only, then
/// restore the override; also returns the evaluations lifted by more than
/// 1 m during `f`. Callers must sample uncached columns.
#[allow(dead_code)]
pub(super) fn with_klippe_outliers_tallied<T>(on: bool, f: impl FnOnce() -> T) -> (T, u64) {
    let prev_tally = KLIPPE_OUTLIERS_TALLY.with(|t| t.replace(0));
    let prev = KLIPPE_OUTLIERS_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    KLIPPE_OUTLIERS_FORCE.with(|c| c.set(prev));
    let count = KLIPPE_OUTLIERS_TALLY.with(|t| t.replace(prev_tally));
    (out, count)
}

/// Strike-slip zone spacing across strike, metres.
const FLOWER_SPACING_M: f64 = 420.0;
/// Half width of a flower-structure pop-up arch, metres.
const FLOWER_HALF_WIDTH_M: f64 = 28.0;
/// Flat crest half width inside the arch before the steep flanks, metres.
const FLOWER_CREST_M: f64 = 10.0;
/// Lift bound, metres.
pub(crate) const FLOWER_MAX_M: f64 = 65.0;
/// Seeded peak lift range, metres.
const FLOWER_MIN_LIFT_M: f64 = 25.0;
/// Seeded zone centre jitter, metres.
const FLOWER_JITTER_M: f64 = 120.0;
/// Along-strike segment length of a pop-up, metres.
const FLOWER_SEGMENT_M: f64 = 600.0;
/// Share of zones that carry a flower structure.
const FLOWER_OCCUPANCY: f64 = 0.6;

/// `--tilted-flower-structures`: transpressional positive flower structures.
/// Strike-slip zones run along `a` with seeded spacing of 420 m across it
/// (jittered by up to 120 m, 60 % occupied). Each zone lifts a narrow
/// pop-up arch: flat 10 m crest, steep smoothstep flanks out to 28 m. Peak
/// lift (25-65 m) is seeded per 600 m strike segment and blended smoothly
/// along strike, so the ridge rises and plunges. Pure in seed and position;
/// within +/-65 m (positive by construction).
fn flower_structures(seed: u32, a: DVec3, b: DVec3, p: DVec3) -> f64 {
    let (u, v) = (p.dot(a), p.dot(b));
    if !u.is_finite() || !v.is_finite() { return 0.0; }
    let zone = (v / FLOWER_SPACING_M).round();
    let zi = zone as i64;
    if fault_hash(seed, 1780, zi) >= FLOWER_OCCUPANCY { return 0.0; }
    let centre = zone * FLOWER_SPACING_M + (fault_hash(seed, 1781, zi) * 2.0 - 1.0) * FLOWER_JITTER_M;
    let d = (v - centre).abs();
    if d >= FLOWER_HALF_WIDTH_M { return 0.0; }
    let arch = 1.0 - super::smooth(FLOWER_CREST_M, FLOWER_HALF_WIDTH_M, d);
    let su = u / FLOWER_SEGMENT_M;
    let s0 = su.floor();
    let t = super::smooth(0.0, 1.0, su - s0);
    let peak = |seg: i64| {
        let key = zi.wrapping_mul(0x0001_0000_0001).wrapping_add(seg);
        FLOWER_MIN_LIFT_M + (FLOWER_MAX_M - FLOWER_MIN_LIFT_M) * fault_hash(seed, 1782, key)
    };
    let height = peak(s0 as i64) * (1.0 - t) + peak(s0 as i64 + 1) * t;
    let lift = (height * arch).clamp(-FLOWER_MAX_M, FLOWER_MAX_M);
    if lift > 1.0 {
        FLOWER_STRUCTURES_TALLY.with(|c| c.set(c.get().saturating_add(1)));
    }
    FLOWER_STRUCTURES_PEAK.with(|m| m.set(m.get().max(lift.abs())));
    lift
}

/// Flower-structure switch; off by default. Set once at startup
/// (`--tilted-flower-structures`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate).
static FLOWER_STRUCTURES_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add transpressional flower structures to tilted folds (startup only).
pub fn set_tilted_flower_structures(on: bool) {
    FLOWER_STRUCTURES_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup flower-structure switch as set by `--tilted-flower-structures`.
pub fn tilted_flower_structures_on() -> bool {
    FLOWER_STRUCTURES_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn flower_structures_enabled() -> bool {
    FLOWER_STRUCTURES_FORCE.with(|f| f.get()).unwrap_or_else(|| FLOWER_STRUCTURES_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the flower-structure switch on this thread.
    static FLOWER_STRUCTURES_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// Probe-only tally of fold evaluations lifted by more than 1 m; never
    /// read by generation. Saturating.
    static FLOWER_STRUCTURES_TALLY: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Probe-only peak |lift| seen on this thread, metres.
    static FLOWER_STRUCTURES_PEAK: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
}

/// Run `f` with flower structures forced on or off on this thread only, then
/// restore the override; also returns the evaluations lifted by more than
/// 1 m and the peak |lift| in metres during `f`. Callers must sample
/// uncached columns.
#[allow(dead_code)]
pub(super) fn with_flower_structures_tallied<T>(on: bool, f: impl FnOnce() -> T) -> (T, u64, f64) {
    let prev_tally = FLOWER_STRUCTURES_TALLY.with(|t| t.replace(0));
    let prev_peak = FLOWER_STRUCTURES_PEAK.with(|t| t.replace(0.0));
    let prev = FLOWER_STRUCTURES_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    FLOWER_STRUCTURES_FORCE.with(|c| c.set(prev));
    let count = FLOWER_STRUCTURES_TALLY.with(|t| t.replace(prev_tally));
    let peak = FLOWER_STRUCTURES_PEAK.with(|t| t.replace(prev_peak));
    (out, count, peak)
}

/// Dip-axis spacing of inverted half-graben cells, metres.
const BUTTRESS_SPACING_M: f64 = 900.0;
/// Seeded fault jitter about the cell centre, metres (keeps the profile
/// inside its cell: 450 - 100 = 350 m > step band + longest taper).
const BUTTRESS_JITTER_M: f64 = 100.0;
/// Width of the steep footwall riser, metres.
const BUTTRESS_STEP_M: f64 = 8.0;
/// Seeded footwall step height range, metres.
const BUTTRESS_MIN_M: f64 = 24.0;
const BUTTRESS_MAX_M: f64 = 48.0;
/// Seeded hanging-wall taper length range, metres.
const BUTTRESS_TAPER_MIN_M: f64 = 180.0;
const BUTTRESS_TAPER_MAX_M: f64 = 320.0;
/// Along-strike segment for the step height blend, metres.
const BUTTRESS_SEGMENT_M: f64 = 700.0;
/// Share of cells that hold an inverted half-graben.
const BUTTRESS_OCCUPANCY: f64 = 0.55;

/// `--tilted-inverted-buttress`: inverted half-grabens. Cells of 900 m along
/// the dip axis `a` hold (55 % occupied) a seeded master fault with seeded
/// polarity. The old basin fill on the hanging wall is pushed up against the
/// footwall buttress: a steep 8 m riser climbs to a 24-48 m step (seeded per
/// 700 m strike segment, blended along strike), then the lift tapers back to
/// zero over 180-320 m into the hanging wall. Synclinal ground (former basin)
/// keeps the full step, crests about half. Zero at cell edges, continuous,
/// pure in seed and position; within 0..=48 m.
fn inverted_buttress(seed: u32, a: DVec3, b: DVec3, p: DVec3, main_phase: f64) -> f64 {
    let (u, v) = (p.dot(a), p.dot(b));
    if !u.is_finite() || !v.is_finite() || !main_phase.is_finite() { return 0.0; }
    let cell = (u / BUTTRESS_SPACING_M).round();
    let ci = cell as i64;
    if fault_hash(seed, 1960, ci) >= BUTTRESS_OCCUPANCY { return 0.0; }
    let fault = cell * BUTTRESS_SPACING_M + (fault_hash(seed, 1961, ci) * 2.0 - 1.0) * BUTTRESS_JITTER_M;
    let polarity = if fault_hash(seed, 1962, ci) < 0.5 { 1.0 } else { -1.0 };
    let taper = BUTTRESS_TAPER_MIN_M + (BUTTRESS_TAPER_MAX_M - BUTTRESS_TAPER_MIN_M) * fault_hash(seed, 1963, ci);
    // Signed distance into the hanging wall.
    let d = polarity * (u - fault);
    if d <= -BUTTRESS_STEP_M || d >= taper { return 0.0; }
    let shape = if d < 0.0 {
        super::smooth(-BUTTRESS_STEP_M, 0.0, d)
    } else {
        1.0 - super::smooth(0.0, taper, d)
    };
    let su = v / BUTTRESS_SEGMENT_M;
    let s0 = su.floor();
    let t = super::smooth(0.0, 1.0, su - s0);
    let height = |seg: i64| {
        let key = ci.wrapping_mul(0x0001_0000_0001).wrapping_add(seg);
        BUTTRESS_MIN_M + (BUTTRESS_MAX_M - BUTTRESS_MIN_M) * fault_hash(seed, 1964, key)
    };
    let h = height(s0 as i64) * (1.0 - t) + height(s0 as i64 + 1) * t;
    let basin = 0.75 - 0.25 * main_phase.sin();
    let lift = (h * basin * shape).clamp(0.0, BUTTRESS_MAX_M);
    let riser = u64::from(d < 0.0 && lift > 1.0);
    INVERTED_BUTTRESS_TALLY.with(|c| {
        let (n, k) = c.get();
        c.set((n.saturating_add(u64::from(lift > 1.0)), k.saturating_add(riser)));
    });
    lift
}

/// Inverted half-graben buttress switch; off by default. Set once at startup
/// (`--tilted-inverted-buttress`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate).
static INVERTED_BUTTRESS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add inverted half-graben buttress steps to tilted strata (startup only).
pub fn set_tilted_inverted_buttress(on: bool) {
    INVERTED_BUTTRESS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup buttress switch as set by `--tilted-inverted-buttress` (ignores
/// the probe-only thread override).
pub fn tilted_inverted_buttress_on() -> bool {
    INVERTED_BUTTRESS_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn inverted_buttress_enabled() -> bool {
    INVERTED_BUTTRESS_FORCE.with(|f| f.get()).unwrap_or_else(tilted_inverted_buttress_on)
}

thread_local! {
    /// Probe-only override of the buttress switch on this thread.
    static INVERTED_BUTTRESS_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// Probe-only tally: (evaluations lifted > 1 m, of those on the footwall
    /// riser). Saturating; never read by generation.
    static INVERTED_BUTTRESS_TALLY: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((0, 0)) };
}

/// Run `f` with the buttress forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_inverted_buttress<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = INVERTED_BUTTRESS_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    INVERTED_BUTTRESS_FORCE.with(|c| c.set(prev));
    out
}

/// Reset this thread's buttress tally and return the previous one.
pub(super) fn take_inverted_buttress_tally() -> (u64, u64) {
    INVERTED_BUTTRESS_TALLY.with(|c| c.replace((0, 0)))
}

/// Fold-level flatiron facet notch spacing along strike, metres (seeded per
/// strike segment within MIN..MIN+SPAN).
const FOLD_FACET_SPACING_MIN_M: f64 = 180.0;
const FOLD_FACET_SPACING_SPAN_M: f64 = 80.0;
/// Strike segment that holds one seeded spacing, metres.
const FOLD_FACET_SEGMENT_M: f64 = 1300.0;
/// Notch depth bounds, metres (cap 28 m).
const FOLD_FACET_DEPTH_MIN_M: f64 = 12.0;
const FOLD_FACET_DEPTH_MAX_M: f64 = 28.0;
/// Limbs only: `|cos(main_phase)|` below this carries facets.
const FOLD_FACET_LIMB_COS: f64 = 0.55;

/// `--tilted-flatiron-fold-facets`: cross-strike V-notches on steep dip limbs.
/// Notches sit 180-260 m apart along `b` (seeded per strike segment), each
/// 12-28 m deep with a V profile that widens down-dip within a tier of two
/// spacings, so the slab between notches is a triangular facet. Only lowers
/// the structural height (never raises peak lift); faded to zero toward
/// `|cos(main_phase)| = 0.55`. Pure in seed and position; within -28..=0 m.
fn flatiron_facets(seed: u32, a: DVec3, b: DVec3, p: DVec3, main_phase: f64) -> f64 {
    let (u, v) = (p.dot(a), p.dot(b));
    if !u.is_finite() || !v.is_finite() || !main_phase.is_finite() { return 0.0; }
    let limb = main_phase.cos().abs();
    if limb >= FOLD_FACET_LIMB_COS { return 0.0; }
    let weight = 1.0 - super::smooth(FOLD_FACET_LIMB_COS - 0.2, FOLD_FACET_LIMB_COS, limb);
    let seg = (v / FOLD_FACET_SEGMENT_M).floor() as i64;
    let spacing = FOLD_FACET_SPACING_MIN_M + FOLD_FACET_SPACING_SPAN_M * fault_hash(seed, 1970, seg);
    let offset = spacing * fault_hash(seed, 1971, seg);
    let k = ((v - offset) / spacing).round();
    let d = (v - offset - k * spacing).abs();
    let id = seg.wrapping_mul(4096).wrapping_add(k as i64);
    let t = (u / (2.0 * spacing) + fault_hash(seed, 1972, id)).rem_euclid(1.0);
    let half = spacing * (0.12 + 0.30 * t);
    if d >= half { return 0.0; }
    let depth = FOLD_FACET_DEPTH_MIN_M + (FOLD_FACET_DEPTH_MAX_M - FOLD_FACET_DEPTH_MIN_M) * fault_hash(seed, 1973, id);
    -(depth * (1.0 - d / half) * weight).clamp(0.0, FOLD_FACET_DEPTH_MAX_M)
}

/// Fold-level flatiron facet switch; off by default. Set once at startup
/// (`--tilted-flatiron-fold-facets`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate). Distinct from the
/// ground-level `tilted_flatiron_facets` gully system.
static FLATIRON_FOLD_FACETS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add fold-level flatiron facets to tilted strata (startup only).
pub fn set_tilted_flatiron_fold_facets(on: bool) {
    FLATIRON_FOLD_FACETS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup switch as set by `--tilted-flatiron-fold-facets` (ignores the
/// probe-only thread override).
pub fn tilted_flatiron_fold_facets_on() -> bool {
    FLATIRON_FOLD_FACETS_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn flatiron_fold_facets_enabled() -> bool {
    FLATIRON_FOLD_FACETS_FORCE.with(|f| f.get()).unwrap_or_else(tilted_flatiron_fold_facets_on)
}

thread_local! {
    /// Probe-only override of the fold facet switch on this thread.
    static FLATIRON_FOLD_FACETS_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with fold facets forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_flatiron_fold_facets<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = FLATIRON_FOLD_FACETS_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    FLATIRON_FOLD_FACETS_FORCE.with(|c| c.set(prev));
    out
}

/// Along-strike spacing of thrust-sheet segments, metres.
const OBLIQUE_SPACING_M: f64 = 520.0;
/// Skew of the transfer zones toward the dip axis (boundary obliquity).
const OBLIQUE_SKEW: f64 = 0.6;
/// Half width of a transfer zone, metres (must stay below half the spacing).
const OBLIQUE_ZONE_M: f64 = 70.0;
/// Lift bound, metres.
const OBLIQUE_MAX_M: f64 = 60.0;
/// Largest seeded fold-phase stagger of a sheet segment, radians.
const OBLIQUE_MAX_SHIFT: f64 = 0.9;
/// Bench height inside a transfer zone, metres.
const OBLIQUE_BENCH_M: f64 = 12.0;

/// `--tilted-oblique-ramps`: staggered thrust sheets joined by oblique
/// transfer zones. Strike `b` is cut into 520 m segments along lines skewed
/// toward the dip axis; each segment shifts the main fold phase by a seeded
/// stagger (up to 0.9 rad), blended by smoothstep across a 70 m transfer
/// zone. The offset is half the change of the main harmonic times 60 m, and
/// inside a zone it is softly terraced into 12 m benches, so the ramp steps
/// down from one sheet to the next. Continuous, pure in seed and position,
/// clamped to +/-60 m.
fn oblique_ramps(seed: u32, a: DVec3, b: DVec3, p: DVec3, main_phase: f64) -> f64 {
    let (u, v) = (p.dot(a), p.dot(b));
    if !u.is_finite() || !v.is_finite() || !main_phase.is_finite() { return 0.0; }
    let sv = (v + OBLIQUE_SKEW * u) / OBLIQUE_SPACING_M + fault_hash(seed, 1790, 0);
    let j = sv.floor();
    let f = sv - j;
    let j = j as i64;
    let stagger = |k: i64| (2.0 * fault_hash(seed, 1791, k) - 1.0) * OBLIQUE_MAX_SHIFT;
    let (dl, du) = (f * OBLIQUE_SPACING_M, (1.0 - f) * OBLIQUE_SPACING_M);
    let w = OBLIQUE_ZONE_M;
    let shift = if dl < du {
        let t = super::smooth(-w, w, dl);
        stagger(j.wrapping_sub(1)) * (1.0 - t) + stagger(j) * t
    } else {
        let t = 1.0 - super::smooth(-w, w, du);
        stagger(j) * (1.0 - t) + stagger(j.wrapping_add(1)) * t
    };
    let offset = 0.5 * OBLIQUE_MAX_M * ((main_phase + shift).sin() - main_phase.sin());
    let q = offset / OBLIQUE_BENCH_M;
    let fl = q.floor();
    let benched = (fl + super::smooth(0.35, 0.65, q - fl)) * OBLIQUE_BENCH_M;
    let zone = 1.0 - super::smooth(0.0, w, dl.min(du));
    (offset + zone * (benched - offset)).clamp(-OBLIQUE_MAX_M, OBLIQUE_MAX_M)
}

/// Oblique transfer-zone ramp switch; off by default. Set once at startup
/// (`--tilted-oblique-ramps`) before any chunk generates. Off leaves terrain
/// byte-identical (gates 736/737, no new gate).
static OBLIQUE_RAMPS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add oblique transfer-zone ramp benches to tilted folds (startup only).
pub fn set_tilted_oblique_ramps(on: bool) {
    OBLIQUE_RAMPS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup oblique-ramp switch as set by `--tilted-oblique-ramps`, for run
/// labels (ignores the probe-only thread override).
pub fn tilted_oblique_ramps_on() -> bool {
    OBLIQUE_RAMPS_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn oblique_ramps_enabled() -> bool {
    OBLIQUE_RAMPS_FORCE.with(|f| f.get()).unwrap_or_else(|| OBLIQUE_RAMPS_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the oblique-ramp switch on this thread.
    static OBLIQUE_RAMPS_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with oblique ramps forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_oblique_ramps<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = OBLIQUE_RAMPS_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    OBLIQUE_RAMPS_FORCE.with(|c| c.set(prev));
    out
}

/// Overturned frontal-limb lift bound, metres.
const OVERTURNED_MAX_M: f64 = 32.0;
/// Phase width past the crest hinge over which the forelimb is reshaped, radians.
const OVERTURNED_SPAN_RAD: f64 = 1.6;

/// `--tilted-overturned-limbs`: asymmetric steepening at the frontal hinge.
/// Just past each anticline crest hinge (`main_phase = pi/2` mod tau, on the
/// descending forelimb) one full sine over `OVERTURNED_SPAN_RAD` lifts the
/// upper forelimb and drops the lower one, pushing the hinge forward so the
/// forelimb steepens toward overturned while the backlimb is untouched. The
/// term is zero at both ends of the span, so it is continuous; strength is
/// seeded per fold cycle (0.5-1.0). Pure in seed and position; within +/-32 m.
fn overturned_fold_limbs(seed: u32, _a: DVec3, _b: DVec3, _p: DVec3, main_phase: f64) -> f64 {
    if !main_phase.is_finite() { return 0.0; }
    let tau = std::f64::consts::TAU;
    let rel = main_phase - std::f64::consts::FRAC_PI_2;
    let cycle = (rel / tau).floor();
    let d = rel - cycle * tau;
    let in_span = (0.0..OVERTURNED_SPAN_RAD).contains(&d);
    OVERTURNED_TALLY.with(|c| {
        let (n, m) = c.get();
        c.set((n.saturating_add(1), m.saturating_add(u64::from(in_span))));
    });
    if !in_span { return 0.0; }
    let k = 0.5 + 0.5 * fault_hash(seed, 1809, cycle as i64);
    let lift = OVERTURNED_MAX_M * k * (tau * d / OVERTURNED_SPAN_RAD).sin();
    lift.clamp(-OVERTURNED_MAX_M, OVERTURNED_MAX_M)
}

/// Overturned-limb switch; off by default. Set once at startup
/// (`--tilted-overturned-limbs`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate).
static OVERTURNED_LIMBS_ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Add overturned frontal-hinge limbs to tilted folds (startup only; the
/// first call wins).
pub fn set_tilted_overturned_limbs(on: bool) {
    let _ = OVERTURNED_LIMBS_ON.set(on);
}

/// Startup overturned-limb switch as set by `--tilted-overturned-limbs`.
pub fn tilted_overturned_limbs_on() -> bool {
    OVERTURNED_LIMBS_ON.get().copied().unwrap_or(false)
}

fn overturned_limbs_enabled() -> bool {
    OVERTURNED_LIMBS_FORCE.with(|f| f.get()).unwrap_or_else(tilted_overturned_limbs_on)
}

thread_local! {
    /// Probe-only override of the overturned-limb switch on this thread.
    static OVERTURNED_LIMBS_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// Probe-only tally: (limb evaluations, evaluations inside the forelimb
    /// hinge span). Saturating; never read by generation.
    static OVERTURNED_TALLY: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((0, 0)) };
}

/// Run `f` with overturned limbs forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_overturned_limbs<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = OVERTURNED_LIMBS_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    OVERTURNED_LIMBS_FORCE.with(|c| c.set(prev));
    out
}

/// Reset this thread's overturned-limb tally and return the previous one.
pub(super) fn take_overturned_tally() -> (u64, u64) {
    OVERTURNED_TALLY.with(|c| c.replace((0, 0)))
}

/// Strike length of one en-echelon fold pod, metres.
const EN_ECHELON_WAVELENGTH_M: f64 = 420.0;
/// Lateral (dip-axis) offset of each pod from the previous one, metres.
const EN_ECHELON_STEP_M: f64 = 140.0;
/// Bound on the pod lift magnitude, metres.
const EN_ECHELON_MAX_M: f64 = 36.0;
/// Skew of pod boundaries toward the dip axis (oblique stepping).
const EN_ECHELON_OBLIQUITY: f64 = 0.35;

/// `--tilted-en-echelon-folds`: strike `b` is cut into 420 m pods along
/// lines skewed toward the dip axis. Each pod is a doubly plunging bump
/// (`sin^2` along strike, zero at both pod ends so the ends are saddles)
/// riding a copy of the main fold harmonic shifted 140 m across strike per
/// pod, so crests step sideways from pod to pod instead of running as one
/// straight ridge. Strength is seeded per pod (0.5-1.0). Continuous and pure
/// in seed and position; within +/-36 m.
fn en_echelon_folds(seed: u32, a: DVec3, b: DVec3, p: DVec3, main_phase: f64) -> f64 {
    let (u, v) = (p.dot(a), p.dot(b));
    if !u.is_finite() || !v.is_finite() || !main_phase.is_finite() { return 0.0; }
    let lambda = EN_ECHELON_WAVELENGTH_M;
    let sv = (v + EN_ECHELON_OBLIQUITY * u) / lambda + fault_hash(seed, 1901, 0);
    let cell = sv.floor();
    let f = sv - cell;
    let along = (std::f64::consts::PI * f).sin().powi(2);
    let k = cell as i64;
    // Main phase advances 1 rad per 610 m of dip axis; step the copy laterally.
    let step = EN_ECHELON_STEP_M / 610.0;
    let lat = (main_phase + (k.rem_euclid(3) as f64) * step).sin();
    let strength = 0.5 + 0.5 * fault_hash(seed, 1902, k);
    let lift = (EN_ECHELON_MAX_M * strength * along * lat).clamp(-EN_ECHELON_MAX_M, EN_ECHELON_MAX_M);
    let core = u64::from(along > 0.5 && lat > 0.5);
    EN_ECHELON_TALLY.with(|c| {
        let (n, m) = c.get();
        c.set((n.saturating_add(1), m.saturating_add(core)));
    });
    lift
}

/// En-echelon fold switch; off by default. Set once at startup
/// (`--tilted-en-echelon-folds`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate).
static EN_ECHELON_FOLDS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Break tilted fold ridges into staggered en-echelon pods (startup only).
pub fn set_tilted_en_echelon_folds(on: bool) {
    EN_ECHELON_FOLDS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup en-echelon switch as set by `--tilted-en-echelon-folds` (ignores
/// the probe-only thread override).
pub fn tilted_en_echelon_folds_on() -> bool {
    EN_ECHELON_FOLDS_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn en_echelon_folds_enabled() -> bool {
    EN_ECHELON_FORCE.with(|f| f.get()).unwrap_or_else(tilted_en_echelon_folds_on)
}

thread_local! {
    /// Probe-only override of the en-echelon switch on this thread.
    static EN_ECHELON_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// Probe-only tally: (pod evaluations, evaluations in a pod crest core).
    /// Saturating; never read by generation.
    static EN_ECHELON_TALLY: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((0, 0)) };
}

/// Run `f` with en-echelon folds forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_en_echelon_folds<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = EN_ECHELON_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    EN_ECHELON_FORCE.with(|c| c.set(prev));
    out
}

/// Reset this thread's en-echelon tally and return the previous one.
pub(super) fn take_en_echelon_tally() -> (u64, u64) {
    EN_ECHELON_TALLY.with(|c| c.replace((0, 0)))
}

/// Bound on the domino block lift magnitude, metres.
const DOMINO_MAX_M: f64 = 38.0;
/// Mean dip-axis width of one rotated fault block, metres.
const DOMINO_WIDTH_M: f64 = 320.0;
/// Strike wavelength of the gentle bend in the fault traces, metres.
const DOMINO_TRACE_BEND_M: f64 = 1700.0;
/// Fault-trace bend amplitude, in block widths.
const DOMINO_TRACE_BEND: f64 = 0.18;

/// `--tilted-domino-blocks`: the dip axis `a` is cut into ~320 m blocks
/// by parallel synthetic normal faults whose traces bend gently along
/// strike. Each block is rotated like a toppled domino: its hanging-wall top
/// is a tilted dip slope rising linearly across the block, and it ends in a
/// sawtooth footwall scarp where the next block starts low again. Throw is
/// seeded per block (0.45-1.0). Pure in seed and position; within +/-38 m.
fn domino_blocks(seed: u32, a: DVec3, b: DVec3, p: DVec3) -> f64 {
    let (u, v) = (p.dot(a), p.dot(b));
    if !u.is_finite() || !v.is_finite() { return 0.0; }
    let bend = DOMINO_TRACE_BEND * (v / DOMINO_TRACE_BEND_M + 6.283 * fault_hash(seed, 2001, 0)).sin();
    let su = u / DOMINO_WIDTH_M + bend + fault_hash(seed, 2002, 0);
    let cell = su.floor();
    let f = su - cell;
    let k = cell as i64;
    let throw = 0.45 + 0.55 * fault_hash(seed, 2003, k);
    // Sawtooth: -1 at the foot of the scarp, rising to +1 at the next fault.
    let lift = (DOMINO_MAX_M * throw * (2.0 * f - 1.0)).clamp(-DOMINO_MAX_M, DOMINO_MAX_M);
    let near_scarp = u64::from(f > 0.9);
    DOMINO_TALLY.with(|c| {
        let (n, m) = c.get();
        c.set((n.saturating_add(1), m.saturating_add(near_scarp)));
    });
    lift
}

/// Domino block switch; off by default. Set once at startup
/// (`--tilted-domino-blocks`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate).
static DOMINO_BLOCKS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Cut tilted strata into rotated normal-fault blocks (startup only).
pub fn set_tilted_domino_blocks(on: bool) {
    DOMINO_BLOCKS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup domino switch as set by `--tilted-domino-blocks` (ignores the
/// probe-only thread override).
pub fn tilted_domino_blocks_on() -> bool {
    DOMINO_BLOCKS_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn domino_blocks_enabled() -> bool {
    DOMINO_FORCE.with(|f| f.get()).unwrap_or_else(tilted_domino_blocks_on)
}

thread_local! {
    /// Probe-only override of the domino switch on this thread.
    static DOMINO_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// Probe-only tally: (block evaluations, evaluations within 10% of a
    /// scarp). Saturating; never read by generation.
    static DOMINO_TALLY: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((0, 0)) };
}

/// Run `f` with domino blocks forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_domino_blocks<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = DOMINO_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    DOMINO_FORCE.with(|c| c.set(prev));
    out
}

/// Reset this thread's domino tally and return the previous one.
pub(super) fn take_domino_tally() -> (u64, u64) {
    DOMINO_TALLY.with(|c| c.replace((0, 0)))
}

/// Syncline keel lift and anticline crest erosion bound, metres.
const PERCHED_MAX_M: f64 = 36.0;
/// Crest erosion depth before the per-cycle strength, metres.
const PERCHED_EROSION_M: f64 = 28.0;
/// `|sin(main_phase)|` ramp where keel or crest weight fades in.
const PERCHED_RAMP_LO: f64 = 0.35;
const PERCHED_RAMP_HI: f64 = 0.85;
/// Strike cell length for the resistant-bed strength, metres.
const PERCHED_STRIKE_M: f64 = 700.0;

/// `--tilted-perched-synclines`: topographic inversion. Resistant keel beds
/// in syncline troughs (`sin(main_phase) < 0`) are lifted and weak anticline
/// cores (`sin > 0`) are eroded, so keels stand as scarped plateaus above
/// crest valleys. Strength is seeded per fold cycle and strike cell
/// (0.5-1.0, smoothly blended along strike); `1 + 0.3 cos` skews the keel so
/// one flank is steeper. Both weights are zero at `sin = 0`, so the term is
/// continuous across cycles. Pure in seed and position; within +/-36 m.
fn perched_synclines(seed: u32, _a: DVec3, b: DVec3, p: DVec3, main_phase: f64) -> f64 {
    let v = p.dot(b);
    if !v.is_finite() || !main_phase.is_finite() { return 0.0; }
    let s = main_phase.sin();
    let keel = super::smooth(PERCHED_RAMP_LO, PERCHED_RAMP_HI, -s);
    let crest = super::smooth(PERCHED_RAMP_LO, PERCHED_RAMP_HI, s);
    if keel <= 0.0 && crest <= 0.0 { return 0.0; }
    let cycle = (main_phase / std::f64::consts::TAU).floor() as i64;
    let sv = v / PERCHED_STRIKE_M;
    let c0 = sv.floor();
    let t = super::smooth(0.0, 1.0, sv - c0);
    let strength = |cell: i64| {
        let key = cycle.wrapping_mul(0x0001_0000_0001).wrapping_add(cell);
        0.5 + 0.5 * fault_hash(seed, 1770, key)
    };
    let k = strength(c0 as i64) * (1.0 - t) + strength(c0 as i64 + 1) * t;
    let skew = (1.0 + 0.3 * main_phase.cos()) / 1.3;
    let lift = PERCHED_MAX_M * k * keel * skew - PERCHED_EROSION_M * k * crest;
    let out = lift.clamp(-PERCHED_MAX_M, PERCHED_MAX_M);
    if out.abs() > 1.0 {
        PERCHED_SYNCLINES_TALLY.with(|c| c.set(c.get().saturating_add(1)));
    }
    PERCHED_SYNCLINES_EXTENT.with(|e| {
        let (lift_max, erode_max) = e.get();
        e.set((lift_max.max(out), erode_max.max(-out)));
    });
    out
}

/// Perched-syncline switch; off by default. Set once at startup
/// (`--tilted-perched-synclines`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate).
static PERCHED_SYNCLINES_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add perched-syncline inversion to tilted folds (startup only).
pub fn set_tilted_perched_synclines(on: bool) {
    PERCHED_SYNCLINES_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup perched-syncline switch as set by `--tilted-perched-synclines`.
pub fn tilted_perched_synclines_on() -> bool {
    PERCHED_SYNCLINES_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn perched_synclines_enabled() -> bool {
    PERCHED_SYNCLINES_FORCE.with(|f| f.get()).unwrap_or_else(|| PERCHED_SYNCLINES_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the perched-syncline switch on this thread.
    static PERCHED_SYNCLINES_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// Probe-only tally of fold evaluations moved by more than 1 m; never
    /// read by generation.
    static PERCHED_SYNCLINES_TALLY: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Probe-only peak keel lift and peak crest erosion (both >= 0 m) seen
    /// on this thread; never read by generation.
    static PERCHED_SYNCLINES_EXTENT: std::cell::Cell<(f64, f64)> = const { std::cell::Cell::new((0.0, 0.0)) };
}

/// Run `f` and return the peak keel lift and peak crest erosion in metres
/// (both >= 0) produced by perched synclines during `f` on this thread.
pub(super) fn with_perched_synclines_extent<T>(f: impl FnOnce() -> T) -> (T, (f64, f64)) {
    let prev = PERCHED_SYNCLINES_EXTENT.with(|e| e.replace((0.0, 0.0)));
    let out = f();
    let extent = PERCHED_SYNCLINES_EXTENT.with(|e| e.replace(prev));
    (out, extent)
}

/// Run `f` with perched synclines forced on or off on this thread only, then
/// restore; also returns the evaluations moved by more than 1 m during `f`.
pub(super) fn with_perched_synclines_tallied<T>(on: bool, f: impl FnOnce() -> T) -> (T, u64) {
    let prev_tally = PERCHED_SYNCLINES_TALLY.with(|t| t.replace(0));
    let prev = PERCHED_SYNCLINES_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    PERCHED_SYNCLINES_FORCE.with(|c| c.set(prev));
    let count = PERCHED_SYNCLINES_TALLY.with(|t| t.replace(prev_tally));
    (out, count)
}

/// Crest threshold on the main fold harmonic: only `sin > 0.72` breaches.
const BREACH_CREST_SIN: f64 = 0.72;
/// Width of the crest shoulder over which the breach deepens, in sine units.
const BREACH_SHOULDER: f64 = 0.14;
/// Deepest axial depression, metres.
const BREACH_DEPTH_MAX_M: f64 = 38.0;
/// Along-strike wavelength of the breach modulation, metres.
const BREACH_STRIKE_WAVE_M: f64 = 420.0;
/// Depth above which a fold evaluation counts as breached in the probe tally.
const BREACH_TALLY_M: f64 = 1.0;

/// Breached-anticline axial valley: erosion that has cut through the crest of
/// a fold exposes its deeper core beds between inward-facing scarps. Depresses
/// the structural height where the main harmonic exceeds 0.72, by up to 38 m,
/// modulated along strike (420 m wavelength, seeded phase) so breaches open
/// and close along the axis. Bounded to [-38, 0] m.
fn breached_anticline(seed: u32, _a: DVec3, b: DVec3, p: DVec3, main_phase: f64) -> f64 {
    let v = p.dot(b);
    if !v.is_finite() || !main_phase.is_finite() { return 0.0; }
    let crest = smooth(BREACH_CREST_SIN, BREACH_CREST_SIN + BREACH_SHOULDER, main_phase.sin());
    if crest <= 0.0 { return 0.0; }
    let offset = fault_hash(seed, 960, 0) * std::f64::consts::TAU;
    let wobble = 0.35 * (v / (BREACH_STRIKE_WAVE_M * 2.7) + fault_hash(seed, 961, 0) * std::f64::consts::TAU).sin();
    let along = 0.5 + 0.5 * (v / BREACH_STRIKE_WAVE_M * std::f64::consts::TAU + offset + wobble).sin();
    let open = smooth(0.25, 0.65, along);
    let depth = (BREACH_DEPTH_MAX_M * crest * open).clamp(0.0, BREACH_DEPTH_MAX_M);
    if depth > BREACH_TALLY_M {
        BREACHED_TALLY.with(|t| t.set(t.get().saturating_add(1)));
    }
    -depth
}

/// Breached-anticline switch; off by default. Set once at startup
/// (`--tilted-breached-anticline`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate).
static BREACHED_ANTICLINE_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Carve axial valleys along tilted fold crests (startup only).
pub fn set_tilted_breached_anticline(on: bool) {
    BREACHED_ANTICLINE_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup breached-anticline switch as set by `--tilted-breached-anticline`.
pub fn tilted_breached_anticline_on() -> bool {
    BREACHED_ANTICLINE_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn breached_anticline_enabled() -> bool {
    BREACHED_FORCE.with(|f| f.get()).unwrap_or_else(|| BREACHED_ANTICLINE_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the breached-anticline switch on this thread.
    static BREACHED_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// Probe-only tally of fold evaluations depressed by more than 1 m on this
    /// thread. Saturating; never read by generation.
    static BREACHED_TALLY: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Run `f` with breached anticlines forced on or off on this thread only, then
/// restore the previous override. Returns `f`'s result and the number of fold
/// evaluations breached by more than 1 m during it. Callers must sample
/// uncached columns.
pub(super) fn with_breached_anticline<T>(on: bool, f: impl FnOnce() -> T) -> (T, u64) {
    let prev = BREACHED_FORCE.with(|c| c.replace(Some(on)));
    let prev_tally = BREACHED_TALLY.with(|t| t.replace(0));
    let out = f();
    let count = BREACHED_TALLY.with(|t| t.replace(prev_tally));
    BREACHED_FORCE.with(|c| c.set(prev));
    (out, count)
}

/// Largest parasitic fold lift either way, metres.
const PARASITIC_MAX_M: f64 = 18.0;
/// Parasitic fold wavelength across strike (along `a`), metres.
const PARASITIC_WAVE_M: f64 = 46.0;
/// Second-harmonic skew; its sign follows the limb so folds verge up-dip.
const PARASITIC_SKEW: f64 = 0.35;
/// Strike cell over which the parasitic amplitude is reseeded, metres.
const PARASITIC_CELL_M: f64 = 260.0;
/// Lift magnitude above which an evaluation counts in the probe tally.
const PARASITIC_TALLY_M: f64 = 2.0;

/// Parasitic limb folds: minor asymmetric folds on the steep limbs of the
/// main fold (S on one limb, Z on the other) so scarp flanks step through
/// alternating ledges. Weighted by `|cos(main_phase)|` through a smooth ramp
/// so crests and troughs stay intact; amplitude 0.55-1.0 per 260 m strike
/// cell. Pure in seed and position; bounded to +/-18 m.
fn parasitic_folds(seed: u32, a: DVec3, b: DVec3, p: DVec3, main_phase: f64) -> f64 {
    let (u, v) = (p.dot(a), p.dot(b));
    if !u.is_finite() || !v.is_finite() || !main_phase.is_finite() { return 0.0; }
    let limb_cos = main_phase.cos();
    let limb = smooth(0.35, 0.85, limb_cos.abs());
    if limb <= 0.0 { return 0.0; }
    let cell = (v / PARASITIC_CELL_M).floor() as i64;
    let cell_amp = 0.55 + 0.45 * fault_hash(seed, 970, cell);
    let offset = fault_hash(seed, 971, 0) * std::f64::consts::TAU;
    let x = u / PARASITIC_WAVE_M * std::f64::consts::TAU + offset + 0.6 * (v / 380.0).sin();
    let vergence = if limb_cos >= 0.0 { 1.0 } else { -1.0 };
    let shape = (x.sin() + vergence * PARASITIC_SKEW * (2.0 * x).sin()) / (1.0 + PARASITIC_SKEW);
    let lift = (PARASITIC_MAX_M * limb * cell_amp * shape).clamp(-PARASITIC_MAX_M, PARASITIC_MAX_M);
    if !lift.is_finite() { return 0.0; }
    if lift.abs() > PARASITIC_TALLY_M {
        PARASITIC_TALLY.with(|t| t.set(t.get().saturating_add(1)));
    }
    lift
}

/// Parasitic limb-fold switch; off by default. Set once at startup
/// (`--tilted-parasitic-folds`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate).
static PARASITIC_FOLDS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add minor parasitic folds on steep tilted fold limbs (startup only).
pub fn set_tilted_parasitic_folds(on: bool) {
    PARASITIC_FOLDS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup parasitic-fold switch as set by `--tilted-parasitic-folds`.
pub fn tilted_parasitic_folds_on() -> bool {
    PARASITIC_FOLDS_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn parasitic_folds_enabled() -> bool {
    PARASITIC_FORCE.with(|f| f.get()).unwrap_or_else(|| PARASITIC_FOLDS_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the parasitic-fold switch on this thread.
    static PARASITIC_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// Probe-only tally of fold evaluations lifted or dropped by more than
    /// 2 m on this thread. Saturating; never read by generation.
    static PARASITIC_TALLY: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Run `f` with parasitic folds forced on or off on this thread only, then
/// restore the previous override. Returns `f`'s result and the number of fold
/// evaluations moved by more than 2 m during it. Callers must sample
/// uncached columns.
pub(super) fn with_parasitic_folds<T>(on: bool, f: impl FnOnce() -> T) -> (T, u64) {
    let prev = PARASITIC_FORCE.with(|c| c.replace(Some(on)));
    let prev_tally = PARASITIC_TALLY.with(|t| t.replace(0));
    let out = f();
    let count = PARASITIC_TALLY.with(|t| t.replace(prev_tally));
    PARASITIC_FORCE.with(|c| c.set(prev));
    (out, count)
}

/// Third-harmonic amplitude of the box-fold transfer.
const BOX_FOLD_H3: f64 = 0.16;
/// Fifth-harmonic amplitude of the box-fold transfer.
const BOX_FOLD_H5: f64 = 0.06;
/// Box-fold scale; keeps the summed harmonics under the pure-sine peak.
const BOX_FOLD_NORM: f64 = 0.90;

/// Box-fold switch; off by default. Set once at startup
/// (`--tilted-box-folds`) before any chunk generates. Off leaves terrain
/// byte-identical (gates 736/737, no new gate).
static BOX_FOLDS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Steepen tilted fold limbs and flatten crests (startup only).
pub fn set_tilted_box_folds(on: bool) {
    BOX_FOLDS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn box_folds_enabled() -> bool {
    BOX_FOLDS_FORCE.with(|f| f.get()).unwrap_or_else(|| BOX_FOLDS_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the box-fold switch on this thread.
    static BOX_FOLDS_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with box folds forced on or off on this thread only, then restore
/// the previous override. Callers must sample uncached columns.
pub(super) fn with_box_folds<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = BOX_FOLDS_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    BOX_FOLDS_FORCE.with(|c| c.set(prev));
    out
}

/// Relative amplitude of the skewed second harmonic of the main fold.
const THRUST_SKEW: f64 = 0.28;

/// Thrust-sheet asymmetry switch; off by default. Set once at startup
/// (`--tilted-thrust-asymmetry`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate).
static THRUST_ASYMMETRY_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Skew the tilted fold into thrust-sheet slabs and scarps (startup only).
pub fn set_tilted_thrust_asymmetry(on: bool) {
    THRUST_ASYMMETRY_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn thrust_asymmetry_enabled() -> bool {
    THRUST_ASYMMETRY_FORCE.with(|f| f.get()).unwrap_or_else(|| THRUST_ASYMMETRY_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the thrust asymmetry switch on this thread.
    static THRUST_ASYMMETRY_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with thrust asymmetry forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_thrust_asymmetry<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = THRUST_ASYMMETRY_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    THRUST_ASYMMETRY_FORCE.with(|c| c.set(prev));
    out
}

/// Harmonic bed-thickness warp: the two wavelengths along the dip axis
/// (metres), their weights (sum 1) and the bound on the warp's slope as a
/// share of the main fold's peak slope (280 m over 610 m per radian).
const BED_THICKNESS_WARP_SHORT_M: f64 = 45.0;
const BED_THICKNESS_WARP_LONG_M: f64 = 120.0;
const BED_THICKNESS_WARP_SHORT_W: f64 = 0.6;
const BED_THICKNESS_WARP_LONG_W: f64 = 0.4;
const BED_THICKNESS_WARP_SHARE: f64 = 0.18;
const BED_THICKNESS_WARP_SLOPE: f64 = BED_THICKNESS_WARP_SHARE * 280.0 / 610.0;

/// Seeded lift, metres, whose slope along the dip axis stays within ±18% of
/// the main fold's peak slope, so beds exposed along the dip thicken and thin
/// in 45 m and 120 m cycles instead of repeating uniformly. Bounded by about
/// ±1 m; continuous everywhere.
fn bed_thickness_warp(seed: u32, p: DVec3) -> f64 {
    let a = axis(seed, 1);
    let x = p.dot(a);
    if !x.is_finite() { return 0.0; }
    let tau = std::f64::consts::TAU;
    let phase_short = tau * fault_hash(seed, 91, 0);
    let phase_long = tau * fault_hash(seed, 92, 0);
    let short = BED_THICKNESS_WARP_SHORT_W * BED_THICKNESS_WARP_SHORT_M / tau
        * (tau * x / BED_THICKNESS_WARP_SHORT_M + phase_short).sin();
    let long = BED_THICKNESS_WARP_LONG_W * BED_THICKNESS_WARP_LONG_M / tau
        * (tau * x / BED_THICKNESS_WARP_LONG_M + phase_long).sin();
    BED_THICKNESS_WARP_SLOPE * (short + long)
}

/// Harmonic bed-thickness warp switch; off by default. Set once at startup
/// (`--tilted-bed-thickness-warp`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate).
static BED_THICKNESS_WARP_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Modulate tilted bed thickness with a bounded harmonic warp (startup only).
pub fn set_tilted_bed_thickness_warp(on: bool) {
    BED_THICKNESS_WARP_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn bed_thickness_warp_enabled() -> bool {
    BED_THICKNESS_WARP_FORCE.with(|f| f.get()).unwrap_or_else(|| BED_THICKNESS_WARP_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the harmonic bed-thickness warp on this thread.
    static BED_THICKNESS_WARP_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with the harmonic bed-thickness warp forced on or off on this
/// thread only, then restore the previous override. Callers must sample
/// uncached columns.
pub(super) fn with_bed_thickness_warp<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = BED_THICKNESS_WARP_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    BED_THICKNESS_WARP_FORCE.with(|c| c.set(prev));
    out
}

/// Mean spacing and seeded jitter of tear faults along their axis, metres;
/// neighbouring faults lie 180-320 m apart.
const TEAR_FAULT_SPACING_M: f64 = 250.0;
const TEAR_FAULT_JITTER_M: f64 = 35.0;
/// Transition zone width range across one tear fault, metres (6-12).
const TEAR_ZONE_MIN_M: f64 = 6.0;
const TEAR_ZONE_SPAN_M: f64 = 6.0;
/// Lateral shift range between neighbouring blocks, metres (18-48).
const TEAR_SHIFT_MIN_M: f64 = 18.0;
const TEAR_SHIFT_SPAN_M: f64 = 30.0;
/// Main fold wavelength along `a` (metres per radian of `main_phase`).
const TEAR_PHASE_SCALE_M: f64 = 610.0;

/// Seeded half shift of tear block `k` along the dip axis, alternating sign
/// so neighbouring blocks are offset by 18-48 m.
fn tear_block_shift(seed: u32, k: i64) -> f64 {
    let half = 0.5 * (TEAR_SHIFT_MIN_M + TEAR_SHIFT_SPAN_M * fault_hash(seed, 71, k));
    if k.rem_euclid(2) == 0 { half } else { -half }
}

/// `--tilted-tear-faults`: high-angle strike-slip tear faults. Planes whose
/// normal is a seeded axis made normal to the fold axis `a` (and leaning
/// toward `b`, so they run oblique) lie 180-320 m apart; each block slides
/// 18-48 m along `a` relative to its neighbours, ramped over a 6-12 m zone,
/// so distinct beds abut across the fault. Returns the shift of
/// `main_phase`, radians. Pure in seed and position.
fn tear_fault_offset(seed: u32, a: DVec3, b: DVec3, p: DVec3) -> f64 {
    let s = axis(seed, 6) + b * 0.35;
    let n = (s - a * a.dot(s)).normalize_or(DVec3::ZERO);
    if n == DVec3::ZERO { return 0.0; }
    let u = p.dot(n);
    let fault = |k: i64| (k as f64 + 0.5) * TEAR_FAULT_SPACING_M + (fault_hash(seed, 70, k) * 2.0 - 1.0) * TEAR_FAULT_JITTER_M;
    let mut k = (u / TEAR_FAULT_SPACING_M).floor() as i64;
    if u >= fault(k) { k += 1; }
    if u < fault(k - 1) { k -= 1; }
    // Block k lies between fault k-1 and fault k; ramp toward the nearer one.
    let (d_lo, d_hi) = (u - fault(k - 1), fault(k) - u);
    let (edge, near, plane) = if d_lo <= d_hi { (d_lo, k - 1, k - 1) } else { (d_hi, k + 1, k) };
    let here = tear_block_shift(seed, k);
    let half = 0.5 * (TEAR_ZONE_MIN_M + TEAR_ZONE_SPAN_M * fault_hash(seed, 72, plane));
    let shift = if edge.abs() >= half {
        here
    } else {
        // t runs 0 at the fault plane to 1 at the zone edge inside this block.
        let t = (edge.abs() / half).clamp(0.0, 1.0);
        let w = 0.5 + 0.5 * (t * t * (3.0 - 2.0 * t));
        let other = tear_block_shift(seed, near);
        other + (here - other) * w
    };
    shift / TEAR_PHASE_SCALE_M
}

/// Tear-fault switch; off by default. Set once at startup
/// (`--tilted-tear-faults`) before any chunk generates. Off leaves terrain
/// byte-identical (gates 736/737, no new gate).
static TEAR_FAULTS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Offset the tilted fold laterally across seeded tear faults (startup only).
pub fn set_tilted_tear_faults(on: bool) {
    TEAR_FAULTS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn tear_faults_enabled() -> bool {
    TEAR_FAULTS_FORCE.with(|f| f.get()).unwrap_or_else(|| TEAR_FAULTS_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the tear-fault switch on this thread.
    static TEAR_FAULTS_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with tear faults forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_tear_faults<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = TEAR_FAULTS_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    TEAR_FAULTS_FORCE.with(|c| c.set(prev));
    out
}

/// Mean spacing and seeded jitter of kink bands in one family, metres.
const KINK_SPACING_M: f64 = 160.0;
const KINK_JITTER_M: f64 = 30.0;
/// Kink zone width range, metres (24-40).
const KINK_WIDTH_MIN_M: f64 = 24.0;
const KINK_WIDTH_SPAN_M: f64 = 16.0;
/// Vertical step range across one kink zone, metres (3.5-6.5).
const KINK_STEP_MIN_M: f64 = 3.5;
const KINK_STEP_SPAN_M: f64 = 3.0;
/// Cosine and sine of the 30 degree lean of each conjugate family from the
/// strike-normal toward the dip axis.
const KINK_COS: f64 = 0.866_025_403_784_438_6;
const KINK_SIN: f64 = 0.5;

/// Level of kink block `k` in the family keyed by `salt`: alternating half
/// steps, so neighbouring blocks differ by 3.5-6.5 m and the sum stays bounded.
fn kink_level(seed: u32, salt: u32, k: i64) -> f64 {
    let half = 0.5 * (KINK_STEP_MIN_M + KINK_STEP_SPAN_M * fault_hash(seed, salt + 1, k));
    if k.rem_euclid(2) == 0 { half } else { -half }
}

/// One kink family with plane normal `n`: blocks between planes about 160 m
/// apart, ramped by a smoothstep over a 24-40 m zone centred on each plane.
fn kink_family(seed: u32, salt: u32, n: DVec3, p: DVec3) -> f64 {
    let u = p.dot(n);
    if !u.is_finite() { return 0.0; }
    let plane = |k: i64| (k as f64 + 0.5) * KINK_SPACING_M + (fault_hash(seed, salt, k) * 2.0 - 1.0) * KINK_JITTER_M;
    let mut k = (u / KINK_SPACING_M).floor() as i64;
    if u >= plane(k) { k += 1; }
    if u < plane(k - 1) { k -= 1; }
    // Block k lies between plane k-1 and plane k; plane j parts blocks j and j+1.
    let j = if u - plane(k - 1) <= plane(k) - u { k - 1 } else { k };
    let d = u - plane(j);
    let half = 0.5 * (KINK_WIDTH_MIN_M + KINK_WIDTH_SPAN_M * fault_hash(seed, salt + 2, j));
    if d.abs() >= half { return kink_level(seed, salt, k); }
    let t = (0.5 + 0.5 * d / half).clamp(0.0, 1.0);
    let s = t * t * (3.0 - 2.0 * t);
    let lo = kink_level(seed, salt, j);
    lo + (kink_level(seed, salt, j + 1) - lo) * s
}

/// `--tilted-kink-bands`: two conjugate families of kink bands whose planes
/// lean 30 degrees either side of the strike-normal (`axis(seed, 5)` made
/// normal to the dip axis `a`). Each zone steepens the beds by a 3.5-6.5 m
/// step over 24-40 m, breaking smooth dip slopes into risers. Pure in seed
/// and position; bounded to about 6.5 m in magnitude.
fn kink_bands(seed: u32, a: DVec3, p: DVec3) -> f64 {
    let s = axis(seed, 5);
    let n = (s - a * a.dot(s)).normalize_or(DVec3::ZERO);
    if n == DVec3::ZERO { return 0.0; }
    let k1 = n * KINK_COS + a * KINK_SIN;
    let k2 = n * KINK_COS - a * KINK_SIN;
    kink_family(seed, 80, k1, p) + kink_family(seed, 83, k2, p)
}

/// Kink-band switch; off by default. Set once at startup
/// (`--tilted-kink-bands`) before any chunk generates. Off leaves terrain
/// byte-identical (gates 736/737, no new gate).
static KINK_BANDS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Step the tilted fold across conjugate kink bands (startup only).
pub fn set_tilted_kink_bands(on: bool) {
    KINK_BANDS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn kink_bands_enabled() -> bool {
    KINK_BANDS_FORCE.with(|f| f.get()).unwrap_or_else(|| KINK_BANDS_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the kink-band switch on this thread.
    static KINK_BANDS_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with kink bands forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_kink_bands<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = KINK_BANDS_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    KINK_BANDS_FORCE.with(|c| c.set(prev));
    out
}

/// Mean spacing and seeded jitter of imbricate thrust ramps along the dip
/// axis, metres.
const SPLAY_SPACING_M: f64 = 220.0;
const SPLAY_JITTER_M: f64 = 40.0;
/// Thrust throw range of one ramp, metres (6-12).
const SPLAY_THROW_MIN_M: f64 = 6.0;
const SPLAY_THROW_SPAN_M: f64 = 6.0;
/// Horizontal width of the low-angle ramp (about 15-20 degrees), metres.
const SPLAY_RAMP_M: f64 = 30.0;
/// Along-strike wavelength over which each splay grows and dies out, metres.
const SPLAY_STRIKE_M: f64 = 700.0;

/// `--tilted-imbricate-splay`: stacked low-angle thrust ramps about 220 m
/// apart along the dip axis `a`. Across each ramp the hanging wall rises by a
/// seeded 6-12 m throw over 30 m, then sinks back linearly across its sheet,
/// a sawtooth that repeats the same hard-over-soft beds up a scarp. The throw
/// fades along strike (`b`) so splays tip out. Pure in seed and position;
/// bounded to 12 m in magnitude.
fn imbricate_splay(seed: u32, a: DVec3, b: DVec3, p: DVec3) -> f64 {
    let u = p.dot(a);
    let v = p.dot(b);
    if !u.is_finite() || !v.is_finite() { return 0.0; }
    let ramp = |k: i64| k as f64 * SPLAY_SPACING_M + (fault_hash(seed, 110, k) * 2.0 - 1.0) * SPLAY_JITTER_M;
    // Sheet k lies between ramp k and ramp k+1; jitter < spacing/2 keeps
    // ramps ordered, so one correction step each way suffices.
    let mut k = (u / SPLAY_SPACING_M).floor() as i64;
    if u < ramp(k) { k -= 1; }
    if u >= ramp(k + 1) { k += 1; }
    let (start, end) = (ramp(k), ramp(k + 1));
    let len = (end - start).max(SPLAY_RAMP_M + 1.0);
    let d = (u - start).max(0.0);
    let phase = fault_hash(seed, 112, k) * std::f64::consts::TAU;
    let strike = 0.5 + 0.5 * (v / SPLAY_STRIKE_M + phase).sin();
    let throw = (SPLAY_THROW_MIN_M + SPLAY_THROW_SPAN_M * fault_hash(seed, 111, k)) * strike;
    let shape = if d < SPLAY_RAMP_M {
        let t = d / SPLAY_RAMP_M;
        t * t * (3.0 - 2.0 * t)
    } else {
        (1.0 - (d - SPLAY_RAMP_M) / (len - SPLAY_RAMP_M)).clamp(0.0, 1.0)
    };
    (throw * shape).clamp(0.0, SPLAY_THROW_MIN_M + SPLAY_THROW_SPAN_M)
}

/// Riser cue at the imbricate ramp fronts, -1..1, matched to `imbricate_splay`:
/// `-sin(2 pi t)` across the 30 m ramp (t = 0 at the toe, 1 at the lip),
/// scaled by the ramp's along-strike share of the full 12 m throw. Lowers the
/// toe and raises the lip so fine relief sharpens each repeated bed into a
/// riser. 0 off the ramps and whenever `--tilted-imbricate-splay` is off.
pub(super) fn imbricate_riser(seed: u32, p: DVec3) -> f64 {
    if !imbricate_splay_enabled() { return 0.0; }
    let (a, b) = (axis(seed, 1), axis(seed, 2));
    let u = p.dot(a);
    let v = p.dot(b);
    if !u.is_finite() || !v.is_finite() { return 0.0; }
    let ramp = |k: i64| k as f64 * SPLAY_SPACING_M + (fault_hash(seed, 110, k) * 2.0 - 1.0) * SPLAY_JITTER_M;
    let mut k = (u / SPLAY_SPACING_M).floor() as i64;
    if u < ramp(k) { k -= 1; }
    if u >= ramp(k + 1) { k += 1; }
    let d = u - ramp(k);
    if !(0.0..SPLAY_RAMP_M).contains(&d) { return 0.0; }
    let phase = fault_hash(seed, 112, k) * std::f64::consts::TAU;
    let strike = 0.5 + 0.5 * (v / SPLAY_STRIKE_M + phase).sin();
    let share = (SPLAY_THROW_MIN_M + SPLAY_THROW_SPAN_M * fault_hash(seed, 111, k)) * strike
        / (SPLAY_THROW_MIN_M + SPLAY_THROW_SPAN_M);
    let t = d / SPLAY_RAMP_M;
    (-(std::f64::consts::TAU * t).sin() * share).clamp(-1.0, 1.0)
}

/// Imbricate-splay switch; off by default. Set once at startup
/// (`--tilted-imbricate-splay`) before any chunk generates. Off leaves
/// terrain byte-identical (gates 736/737, no new gate).
static IMBRICATE_SPLAY_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Repeat tilted beds across stacked thrust ramps (startup only).
pub fn set_tilted_imbricate_splay(on: bool) {
    IMBRICATE_SPLAY_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn imbricate_splay_enabled() -> bool {
    IMBRICATE_SPLAY_FORCE.with(|f| f.get()).unwrap_or_else(|| IMBRICATE_SPLAY_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the imbricate-splay switch on this thread.
    static IMBRICATE_SPLAY_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with imbricate splay forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_imbricate_splay<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = IMBRICATE_SPLAY_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    IMBRICATE_SPLAY_FORCE.with(|c| c.set(prev));
    out
}

/// Relative amplitude of the third harmonic in the main fold.
const CHEVRON_HARMONIC: f64 = 0.18;
/// Peak of `sin x + 0.18 sin 3x` is `s(1.54 - 0.72 s^2)` at `s^2 = 1.54/2.16`,
/// about 0.866888; dividing by it keeps the unit crest of the plain sine
/// (flatter slabs, steeper limbs), bounded to 1 in magnitude.
const CHEVRON_NORM: f64 = 1.0 / 0.866_888;

/// Chevron-hinge switch; off by default. Set once at startup
/// (`--tilted-chevron-hinges`) before any chunk generates. Off leaves terrain
/// byte-identical (gates 736/737, no new gate).
static CHEVRON_HINGES_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Sharpen tilted fold hinges with a third harmonic (startup only).
pub fn set_tilted_chevron_hinges(on: bool) {
    CHEVRON_HINGES_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn chevron_hinges_enabled() -> bool {
    CHEVRON_HINGES_FORCE.with(|f| f.get()).unwrap_or_else(|| CHEVRON_HINGES_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the chevron-hinge switch on this thread.
    static CHEVRON_HINGES_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// Probe-only count of `fold` calls that took the chevron branch.
    static CHEVRON_FOLD_TALLY: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Read and clear this thread's chevron fold tally.
pub(super) fn take_chevron_fold_tally() -> u64 {
    CHEVRON_FOLD_TALLY.with(|c| c.replace(0))
}

/// Run `f` with chevron hinges forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_chevron_hinges<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = CHEVRON_HINGES_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    CHEVRON_HINGES_FORCE.with(|c| c.set(prev));
    out
}

/// Cross-joint spacing range and vertical block step range, metres.
const DIP_JOINT_MIN_M: f64 = 14.0;
const DIP_JOINT_SPAN_M: f64 = 8.0;
const DIP_STEP_MIN_M: f64 = 1.5;
const DIP_STEP_SPAN_M: f64 = 1.5;

/// `--tilted-dip-joints`: conjugate cross-joints along the strike
/// (`axis(seed, 4)` made normal to the dip `axis(seed, 1)`) and the dip cut the
/// beds into blocks 14 m to 22 m across; each block is lifted by a seeded
/// offset whose range grows from 1.5 m to 3.0 m with dip-slope alignment
/// `|cos(main_phase)|`, so smooth dip slabs break into stepped blocks.
fn dip_joints(seed: u32, a: DVec3, p: DVec3, main_phase: f64) -> f64 {
    let s = axis(seed, 4);
    let strike = (s - a * a.dot(s)).normalize_or(DVec3::ZERO);
    let strike_m = DIP_JOINT_MIN_M + DIP_JOINT_SPAN_M * fault_hash(seed, 47, 0);
    let dip_m = DIP_JOINT_MIN_M + DIP_JOINT_SPAN_M * fault_hash(seed, 48, 0);
    let i = (p.dot(strike) / strike_m).floor() as i64;
    let j = (p.dot(a) / dip_m).floor() as i64;
    let block = i.wrapping_mul(0x9E37_79B9_7F4A_7C15_u64 as i64) ^ j.wrapping_mul(0x3243_F6A8_885A_308D);
    let step = DIP_STEP_MIN_M + DIP_STEP_SPAN_M * main_phase.cos().abs();
    step * (fault_hash(seed, 49, block) - 0.5)
}

/// Dip-parallel notch joints: strike segment length, notch spacing range,
/// notch width range, lip drop share of the riser and least riser, metres.
const DIP_NOTCH_SEGMENT_M: f64 = 120.0;
const DIP_NOTCH_MIN_M: f64 = 9.0;
const DIP_NOTCH_SPAN_M: f64 = 18.0;
const DIP_NOTCH_WIDTH_MIN_M: f64 = 2.0;
const DIP_NOTCH_WIDTH_SPAN_M: f64 = 2.0;
const DIP_NOTCH_DROP: f64 = 0.35;
const DIP_NOTCH_MIN_RISER_M: f64 = 3.0;

/// `--tilted-dip-joints`: a joint set parallel to the dip cuts bench lips
/// into 2-4 m notches. Joints are spaced 9-27 m along the strike, the spacing
/// seeded per 120 m strike segment. Returns the notch weight at `p` (1 at the
/// joint centre, fading to 0 at its edge); 0 when no strike is defined.
fn dip_notch(seed: u32, p: DVec3, dip_dir: DVec3) -> f64 {
    let up = p.normalize_or(DVec3::Y);
    let strike = up.cross(dip_dir).normalize_or(DVec3::ZERO);
    if strike == DVec3::ZERO { return 0.0; }
    let u = p.dot(strike);
    let seg = (u / DIP_NOTCH_SEGMENT_M).floor() as i64;
    let spacing = DIP_NOTCH_MIN_M + DIP_NOTCH_SPAN_M * fault_hash(seed, 50, seg);
    let offset = spacing * fault_hash(seed, 51, seg);
    let k = ((u - offset) / spacing).round();
    let d = (u - offset - k * spacing).abs();
    let half = 0.5 * (DIP_NOTCH_WIDTH_MIN_M + DIP_NOTCH_WIDTH_SPAN_M * fault_hash(seed, 52, seg.wrapping_mul(64).wrapping_add(k as i64)));
    if d >= half { return 0.0; }
    1.0 - smooth((half - 0.5).max(0.0), half, d)
}

/// Dip-joint switch; off by default. Set once at startup
/// (`--tilted-dip-joints`) before any chunk generates. Off leaves terrain
/// byte-identical (gates 736/737, no new gate).
static DIP_JOINTS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add cross-joint block stepping to the tilted fold (startup only).
pub fn set_tilted_dip_joints(on: bool) {
    DIP_JOINTS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// World system `tilted_dip_joints` (assets/systems.ron, default off), set when
/// a world publishes its systems; ORed with the startup flag.
static DIP_JOINTS_WORLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Set from the open world's `tilted_dip_joints` system when it publishes.
pub fn set_tilted_dip_joints_world(on: bool) {
    DIP_JOINTS_WORLD.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn dip_joints_enabled() -> bool {
    DIP_JOINTS_FORCE.with(|f| f.get()).unwrap_or_else(|| {
        DIP_JOINTS_ON.load(std::sync::atomic::Ordering::Relaxed)
            || DIP_JOINTS_WORLD.load(std::sync::atomic::Ordering::Relaxed)
    })
}

thread_local! {
    /// Probe-only override of the dip-joint switch on this thread (A/B probes).
    static DIP_JOINTS_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with dip joints forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_dip_joints<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = DIP_JOINTS_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    DIP_JOINTS_FORCE.with(|c| c.set(prev));
    out
}

/// Detachment-core thickening: lift bound, strike cell length, metres; core
/// half-width range and plateau share of it, radians of fold phase.
const DETACHMENT_CORE_MAX_M: f64 = 38.0;
const DETACHMENT_CORE_STRIKE_M: f64 = 640.0;
const DETACHMENT_CORE_SPAN_MIN_RAD: f64 = 0.7;
const DETACHMENT_CORE_SPAN_RANGE_RAD: f64 = 0.5;
const DETACHMENT_CORE_PLATEAU: f64 = 0.45;

/// Seeded core strength (0.5-1.0) and half-width for one fold cycle and
/// strike cell, from `carve::corner`.
fn detachment_core_cell(seed: u32, cycle: i64, cell: i64) -> (f64, f64) {
    let (jitter, f) = super::carve::corner(seed ^ 0x0CB0_EB85, cycle, cell, 737);
    (0.75 + 0.5 * f, DETACHMENT_CORE_SPAN_MIN_RAD + DETACHMENT_CORE_SPAN_RANGE_RAD * (jitter.x + 0.5))
}

/// World system `tilted_detachment_core`: disharmonic thickening of ductile
/// anticline cores above a detachment. Within a seeded half-width of each
/// crest hinge (`main_phase = pi/2` mod tau) the structural height gains a
/// flat-topped bulge whose shoulders fall off steeply, so the core swells and
/// the competent flanking beds stand as sharper risers. Strength and width are
/// seeded per fold cycle and blended across 640 m strike cells, so the term is
/// continuous. Zero outside anticline cores; pure in seed and position;
/// within +/-38 m.
fn detachment_core_thickening(seed: u32, _a: DVec3, b: DVec3, p: DVec3, main_phase: f64) -> f64 {
    if !main_phase.is_finite() { return 0.0; }
    let tau = std::f64::consts::TAU;
    let rel = main_phase - std::f64::consts::FRAC_PI_2 + std::f64::consts::PI;
    let cycle_f = (rel / tau).floor();
    let d = (rel - cycle_f * tau - std::f64::consts::PI).abs();
    let s = p.dot(b) / DETACHMENT_CORE_STRIKE_M;
    if !s.is_finite() { return 0.0; }
    let cell_f = s.floor();
    let t = s - cell_f;
    let t = t * t * (3.0 - 2.0 * t);
    let (cycle, cell) = (cycle_f as i64, cell_f as i64);
    let (k0, w0) = detachment_core_cell(seed, cycle, cell);
    let (k1, w1) = detachment_core_cell(seed, cycle, cell.wrapping_add(1));
    let (k, span) = (k0 + (k1 - k0) * t, w0 + (w1 - w0) * t);
    if d >= span { return 0.0; }
    let core = 1.0 - smooth(span * DETACHMENT_CORE_PLATEAU, span, d);
    (DETACHMENT_CORE_MAX_M * k * core).clamp(-DETACHMENT_CORE_MAX_M, DETACHMENT_CORE_MAX_M)
}

/// Set from the open world's `tilted_detachment_core` system when it
/// publishes. Off (default) leaves gates 736/737 byte-identical.
static DETACHMENT_CORE_WORLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Set from the open world's `tilted_detachment_core` system when it publishes.
pub fn set_tilted_detachment_core_world(on: bool) {
    DETACHMENT_CORE_WORLD.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn detachment_core_enabled() -> bool {
    DETACHMENT_CORE_FORCE.with(|f| f.get())
        .unwrap_or_else(|| DETACHMENT_CORE_WORLD.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the detachment-core switch on this thread (A/B probes).
    static DETACHMENT_CORE_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with detachment-core thickening forced on or off on this thread
/// only, then restore the previous override. Callers must sample uncached columns.
pub(super) fn with_detachment_core<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = DETACHMENT_CORE_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    DETACHMENT_CORE_FORCE.with(|c| c.set(prev));
    out
}

/// Flatiron facets: strike segment length, gully spacing range along the
/// strike, gully depth range, facet tier length in wavelengths, metres.
const FACET_SEGMENT_M: f64 = 256.0;
const FACET_WAVE_MIN_M: f64 = 28.0;
const FACET_WAVE_SPAN_M: f64 = 36.0;
const FACET_DEPTH_MIN_M: f64 = 3.0;
const FACET_DEPTH_SPAN_M: f64 = 6.0;
const FACET_TIER_WAVES: f64 = 2.0;
/// Slope (tan) where incision starts and is full; footprint fade, metres.
const FACET_SLOPE_START: f64 = 0.12;
const FACET_SLOPE_FULL: f64 = 0.35;
const FACET_FADE_START_M: f64 = 32.0;
const FACET_FADE_END_M: f64 = 96.0;
/// Resistant beds (resistance at least this) keep their riser: only this
/// share of the gully cuts through them.
const FACET_HARD_RESIST: f64 = 0.6;
const FACET_HARD_KEEP: f64 = 0.3;

/// Flatiron facets: down-dip gullies spaced 28-64 m along the strike (seeded
/// per 256 m strike segment), each 3-9 m deep with a V profile. The gully
/// widens down-dip within each tier of two wavelengths, so the rock between
/// neighbouring gullies is a triangular facet with its apex upslope.
/// Returns the gully depth at `p` (0 outside a gully or with no strike).
fn flatiron_gully(seed: u32, p: DVec3, dip_dir: DVec3) -> f64 {
    let up = p.normalize_or(DVec3::Y);
    let strike = up.cross(dip_dir).normalize_or(DVec3::ZERO);
    if strike == DVec3::ZERO { return 0.0; }
    let u = p.dot(strike);
    let seg = (u / FACET_SEGMENT_M).floor() as i64;
    let wave = FACET_WAVE_MIN_M + FACET_WAVE_SPAN_M * fault_hash(seed, 160, seg);
    let offset = wave * fault_hash(seed, 161, seg);
    let k = ((u - offset) / wave).round();
    let d = (u - offset - k * wave).abs();
    let id = seg.wrapping_mul(1024).wrapping_add(k as i64);
    let v = p.dot(dip_dir) / (FACET_TIER_WAVES * wave) + fault_hash(seed, 162, id);
    let t = v.rem_euclid(1.0);
    let half = wave * (0.12 + 0.30 * t);
    if d >= half { return 0.0; }
    let depth = FACET_DEPTH_MIN_M + FACET_DEPTH_SPAN_M * fault_hash(seed, 163, id);
    depth * (1.0 - d / half)
}

/// Flatiron facet switch; off by default. Off leaves terrain byte-identical
/// (gates 736/737, no new gate).
static FLATIRON_FACETS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Set from the open world's `tilted_flatiron_facets` system when it publishes.
pub fn set_tilted_flatiron_facets(on: bool) {
    FLATIRON_FACETS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// World state of the flatiron facet switch (ignores probe overrides).
pub fn tilted_flatiron_facets_on() -> bool {
    FLATIRON_FACETS_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn flatiron_facets_enabled() -> bool {
    FLATIRON_FACETS_FORCE.with(|f| f.get()).unwrap_or_else(tilted_flatiron_facets_on)
}

thread_local! {
    /// Probe-only override of the flatiron facet switch on this thread (A/B probes).
    static FLATIRON_FACETS_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with flatiron facets forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_flatiron_facets<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = FLATIRON_FACETS_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    FLATIRON_FACETS_FORCE.with(|c| c.set(prev));
    out
}

/// Gully incision at the ground (negative lift): weighted by slope exposure,
/// footprint fade, openness and belt; resistant beds keep most of their riser.
fn flatiron_incision(col: &Column, top: f64, footprint: f64, slope: f64, open: f64) -> f64 {
    if col.facet <= 0.0 || footprint >= FACET_FADE_END_M { return 0.0; }
    let w = smooth(FACET_SLOPE_START, FACET_SLOPE_FULL, slope)
        * (1.0 - smooth(FACET_FADE_START_M, FACET_FADE_END_M, footprint))
        * open.clamp(0.0, 1.0) * col.belt.clamp(0.0, 1.0);
    if w <= 0.0 { return 0.0; }
    let keep = if strata::bed(bed_coord(col, top)).resist >= FACET_HARD_RESIST { FACET_HARD_KEEP } else { 1.0 };
    -col.facet * w * keep
}

/// Amplitude and wavelength scale of the parasitic drag folds, metres.
const DRAG_FOLD_M: f64 = 12.0;
const DRAG_FOLD_SCALE_M: f64 = 55.0;

/// `--tilted-drag-folds`: minor folds along `axis(seed, 3)` scaled by the
/// square of the main fold's limb steepness `cos(main_phase)`, so steep limbs
/// (scarps) repeat beds while crests and troughs stay clean.
fn drag_folds(p: DVec3, c: DVec3, main_phase: f64) -> f64 {
    let limb_steepness = main_phase.cos();
    DRAG_FOLD_M * (p.dot(c) / DRAG_FOLD_SCALE_M).sin() * limb_steepness.powi(2)
}

/// Drag fold switch; off by default. Set once at startup
/// (`--tilted-drag-folds`) before any chunk generates. Off leaves terrain
/// byte-identical (gates 736/737, no new gate).
static DRAG_FOLDS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add steep-limb drag folds to the tilted fold (startup only).
pub fn set_tilted_drag_folds(on: bool) {
    DRAG_FOLDS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn drag_folds_enabled() -> bool {
    DRAG_FOLDS_FORCE.with(|f| f.get()).unwrap_or_else(|| DRAG_FOLDS_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the drag fold switch on this thread (A/B probes).
    static DRAG_FOLDS_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with drag folds forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
#[allow(dead_code)]
pub(super) fn with_drag_folds<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = DRAG_FOLDS_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    DRAG_FOLDS_FORCE.with(|c| c.set(prev));
    out
}

/// Plunge phase of the main fold, radians per 750 m along the strike at most.
const PLUNGE_PHASE_RAD: f64 = 0.35;
const PLUNGE_PHASE_M: f64 = 750.0;
/// Culmination/depression of the fold axis along the strike: amplitude and
/// length scale, metres (axis slope at most about 0.04, a 2-degree plunge).
const PLUNGE_CULMINATION_M: f64 = 100.0;
const PLUNGE_CULMINATION_SCALE_M: f64 = 2400.0;

/// `--tilted-fold-plunge`: the main fold's crest line wanders and rises and
/// falls along the strike (perpendicular to the main fold axis), so crests
/// close into bed noses instead of running as endless parallel stripes.
/// Returns (phase added to the main fold, rad; axis lift, m).
fn fold_plunge(seed: u32, a: DVec3, p: DVec3) -> (f64, f64) {
    let s = axis(seed, 4);
    let strike = (s - a * a.dot(s)).normalize_or(DVec3::ZERO);
    let along = p.dot(strike);
    let shift = f64::from(seed % 997) * 0.0063;
    (PLUNGE_PHASE_RAD * (along / PLUNGE_PHASE_M + shift).sin(),
     PLUNGE_CULMINATION_M * (along / PLUNGE_CULMINATION_SCALE_M + 1.7 + shift).sin())
}

/// Fold plunge switch; off by default. Set once at startup
/// (`--tilted-fold-plunge`) before any chunk generates. Off leaves terrain
/// byte-identical (gates 736/737, no new gate).
static FOLD_PLUNGE_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add the along-strike plunge to the tilted fold (startup only).
pub fn set_tilted_fold_plunge(on: bool) {
    FOLD_PLUNGE_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn fold_plunge_enabled() -> bool {
    FOLD_PLUNGE_FORCE.with(|f| f.get()).unwrap_or_else(|| FOLD_PLUNGE_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the fold plunge switch on this thread (A/B probes).
    static FOLD_PLUNGE_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with the fold plunge forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_fold_plunge<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = FOLD_PLUNGE_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    FOLD_PLUNGE_FORCE.with(|c| c.set(prev));
    out
}

/// Wavelength of the transverse cross-fold along the strike, metres.
const CROSS_FOLD_WAVELENGTH_M: f64 = 380.0;
/// Amplitude of the transverse cross-fold, metres.
const CROSS_FOLD_AMPLITUDE_M: f64 = 65.0;

/// `--tilted-cross-fold`: a second fold set along the strike (axis 4
/// orthogonalized to the main axis) interferes with the main fold, closing
/// parallel stripes into domes and basins. Returns lift in metres.
fn cross_fold(seed: u32, a: DVec3, p: DVec3) -> f64 {
    let s = axis(seed, 4);
    let strike = (s - a * a.dot(s)).normalize_or(DVec3::ZERO);
    let shift = f64::from(seed % 991) * 0.0071;
    CROSS_FOLD_AMPLITUDE_M * (p.dot(strike) * std::f64::consts::TAU / CROSS_FOLD_WAVELENGTH_M + shift).sin()
}

/// Cross-fold switch; off by default. Set once at startup
/// (`--tilted-cross-fold`) before any chunk generates. Off leaves terrain
/// byte-identical (gates 736/737, no new gate).
static CROSS_FOLD_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add the transverse dome-and-basin cross-fold to the tilted fold (startup only).
pub fn set_tilted_cross_fold(on: bool) {
    CROSS_FOLD_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn cross_fold_enabled() -> bool {
    CROSS_FOLD_FORCE.with(|f| f.get()).unwrap_or_else(|| CROSS_FOLD_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the cross-fold switch on this thread (A/B probes).
    static CROSS_FOLD_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with the cross-fold forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_cross_fold<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = CROSS_FOLD_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    CROSS_FOLD_FORCE.with(|c| c.set(prev));
    out
}

/// Spacing of the cross-strike fault corridors, metres.
const STRIKE_FAULT_SPACING_M: f64 = 420.0;
/// Seeded shift of each fault inside its corridor, metres (either way).
const STRIKE_FAULT_JITTER_M: f64 = 90.0;
/// Smallest and range of the vertical throw across one fault, metres (25-60).
const STRIKE_FAULT_THROW_MIN_M: f64 = 25.0;
const STRIKE_FAULT_THROW_SPAN_M: f64 = 35.0;
/// Half width of the smoothstep ramp across a fault, metres.
const STRIKE_FAULT_RAMP_HALF_M: f64 = 18.0;

/// Seeded half throw of fault block `k`, alternating sign so neighbouring
/// blocks differ by 25-60 m and the lift stays within +-30 m.
fn strike_block_lift(seed: u32, k: i64) -> f64 {
    let half = 0.5 * (STRIKE_FAULT_THROW_MIN_M + STRIKE_FAULT_THROW_SPAN_M * fault_hash(seed, 62, k));
    if k.rem_euclid(2) == 0 { half } else { -half }
}

/// `--tilted-fault-throw`: cross-strike fault planes (normal along the strike,
/// orthogonal to the main fold axis) about 420 m apart step the structural
/// height by 25-60 m with a smoothstep ramp, so ridges break out of parallel
/// stripes and scarps expose fresh bed contacts. Pure in seed and position.
fn strike_fault_throw(seed: u32, a: DVec3, p: DVec3) -> f64 {
    let s = axis(seed, 5);
    let n = (s - a * a.dot(s)).normalize_or(DVec3::ZERO);
    if n == DVec3::ZERO { return 0.0; }
    let u = p.dot(n);
    let fault = |k: i64| (k as f64 + 0.5) * STRIKE_FAULT_SPACING_M + (fault_hash(seed, 61, k) * 2.0 - 1.0) * STRIKE_FAULT_JITTER_M;
    let mut k = (u / STRIKE_FAULT_SPACING_M).floor() as i64;
    if u >= fault(k) { k += 1; }
    // Block k lies between fault k-1 and fault k; ramp toward the nearer one.
    let (d_lo, d_hi) = (u - fault(k - 1), fault(k) - u);
    let (edge, near) = if d_lo <= d_hi { (-d_lo, k - 1) } else { (d_hi, k + 1) };
    let here = strike_block_lift(seed, k);
    if edge.abs() >= STRIKE_FAULT_RAMP_HALF_M { return here; }
    // t runs 0 at the fault plane to 1 at the ramp edge inside this block.
    let t = (edge.abs() / STRIKE_FAULT_RAMP_HALF_M).clamp(0.0, 1.0);
    let w = 0.5 + 0.5 * (t * t * (3.0 - 2.0 * t));
    let other = strike_block_lift(seed, near);
    other + (here - other) * w
}

/// Cross-strike fault throw switch; off by default. Set once at startup
/// (`--tilted-fault-throw`) before any chunk generates. Off leaves terrain
/// byte-identical (gates 736/737, no new gate).
static FAULT_THROW_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Offset the tilted fold across seeded cross-strike faults (startup only).
pub fn set_tilted_fault_throw(on: bool) {
    FAULT_THROW_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn fault_throw_enabled() -> bool {
    FAULT_THROW_FORCE.with(|f| f.get()).unwrap_or_else(|| FAULT_THROW_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the cross-strike fault throw switch on this thread.
    static FAULT_THROW_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with the cross-strike fault throw forced on or off on this thread
/// only, then restore the previous override. Callers must sample uncached columns.
pub(super) fn with_fault_throw<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = FAULT_THROW_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    FAULT_THROW_FORCE.with(|c| c.set(prev));
    out
}

/// Foothill bridge switch; off by default. Set once at startup
/// (`--tilted-foothill-bridge`) before any chunk generates. Off leaves terrain
/// byte-identical (gate 737, no new gate).
static FOOTHILL_BRIDGE_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Extend the gate 737 low-hill ramp to 130 m foothills (startup only).
pub fn set_tilted_foothill_bridge(on: bool) {
    FOOTHILL_BRIDGE_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn foothill_bridge_enabled() -> bool {
    FOOTHILL_BRIDGE_FORCE.with(|f| f.get()).unwrap_or_else(|| FOOTHILL_BRIDGE_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the foothill bridge switch on this thread.
    static FOOTHILL_BRIDGE_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with the foothill bridge forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_foothill_bridge<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = FOOTHILL_BRIDGE_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    FOOTHILL_BRIDGE_FORCE.with(|c| c.set(prev));
    out
}

/// Share of the tilted package at a column, 0 on low cratons and 1 in belts
/// and on high ground: a range standing 300 m over the sea was raised by
/// deformation whatever the collision field says (short histories leave it
/// weak). `relief` is the solved surface above sea level, read from the same
/// coarse field by the shape and the rock so they agree. The edge follows a
/// broad noise so the change of rock wanders instead of tracing a contour.
///
/// Returns the share and the scale on `fold`. Gate 737 (`low`) adds a ramp
/// for 25-90 m hills with at least 20 m relief at 0.3 of the fold (about 8
/// degrees dip); it is zero from 90 m up, so higher columns are unchanged.
fn belt(seed: u32, p: DVec3, collision: f64, relief: f64, low: bool) -> (f64, f64) {
    let edge = super::noise(seed, p / 900.0, 736_011) - 0.5;
    let full = smooth(0.15, 0.55, collision + edge * 0.25).max(smooth(90.0, 280.0, relief + edge * 80.0));
    // Foothill bridge (opt-in): the ramp fades over 105-130 m instead of
    // 75-90 m, overlapping `full`, so 75-120 m foothills keep their benches.
    let bridge = low && foothill_bridge_enabled();
    let top = if bridge { 130.0 } else { 90.0 };
    if !low || !(20.0..top).contains(&relief) { return (full, 1.0); }
    let fade = if bridge { smooth(105.0, 130.0, relief) } else { smooth(75.0, 90.0, relief) };
    let hill = smooth(25.0, 55.0, relief + edge * 30.0) * (1.0 - fade);
    if hill <= full { return (full, 1.0); }
    // Blend to the full dip where the steep package also reaches the column.
    (hill, 0.3 + 0.7 * (full / hill))
}

fn low_ramp(generator: u32) -> bool { engine_voxel::uses_buried_history(generator) }

/// Height the ground gains where resistant tilted beds cross a slope: cliffs
/// over benches that dip with the beds. Three scales of the same formation
/// rule: 17 m ledges near the player, 51 m bands across a hillside and 153 m
/// cliff formations that give a whole range its slab and scarp. Each fades
/// before the footprint can alias it, so the horizon keeps the large forms.
pub(super) fn bench(seed: u32, p: DVec3, top: f64, footprint: f64, collision: f64, relief: f64, slope: f64, open: f64) -> f64 {
    if bench_skipped(footprint, open) { return 0.0; }
    bench_at(&column(seed, p, collision, relief), top, footprint, slope, open)
}

/// Fold and belt of one surface column, solved once and reused by the bench
/// scales and every rock query down the column. Bit-identical to the
/// per-call solve: `fold` is only read where `belt > 0`.
#[derive(Clone, Copy)]
pub(super) struct Column {
    fold: f64,
    belt: f64,
    /// The belt-edge dither of `rock` lets the tilted package show here.
    shown: bool,
    /// Gate 740 fault throw added to the bed coordinate by the rock lookups,
    /// and the throw of the softer side inside a 1 m crush band. Zero and
    /// `None` on older generators.
    throw: f64,
    crush: Option<f64>,
    /// Gate 740: horizontal unit direction the beds dip toward (tangent part
    /// of the scaled fold gradient). Zero on older generators and off-belt.
    dip_dir: DVec3,
    /// Gate 737 low-hill ramp: least slope the bench exposure reads, so beds
    /// dipping about 8 degrees crop out as benches on gentle 25-90 m hills.
    /// Zero off the ramp and on older generators (bench unchanged).
    exposure_floor: f64,
    /// Gate 740 strike-joint shift of the bench bed coordinate, metres: a
    /// constant per joint block along the strike, so bench edges retreat in
    /// blocky steps. Zero unless `--tilted-joints` is on.
    joint: f64,
    /// Gate 737 low-hill column with `--tilted-low-hill-ledges` on: the fine
    /// bench cycle tightens from 17 m to 10.5 m where the slope exceeds 0.20.
    /// False off the ramp, from 90 m up and when the switch is off.
    ledges: bool,
    /// Seed of the bed-thickness warp when `set_tilted_bed_thickness` is on
    /// and the column shows the package; `None` keeps the plain bed coordinate.
    warp: Option<u32>,
    /// Gate 740 with `--tilted-fault-recess` on: distance to the nearest fault
    /// plane within `RECESS_HALF_MAX_M` and the recess depth share there.
    /// `None` when the switch is off, so terrain stays byte-identical.
    fault_gap: Option<(f64, f64)>,
    /// Seed of the per-bed resistance when `set_tilted_bed_resistance` is on
    /// and the column shows the package; `None` keeps benches unchanged.
    resist: Option<u32>,
    /// Dip-joint notch weight (0-1) with `--tilted-dip-joints` on: the bench
    /// lip drops by up to 0.35 of the riser here. Zero when the switch is off.
    notch: f64,
    /// Flatiron gully depth at this point, metres, before slope, openness and
    /// bed-resistance weighting. Zero when `tilted_flatiron_facets` is off.
    facet: f64,
}

/// Low-hill ledge switch; off by default. Set once at startup
/// (`--tilted-low-hill-ledges`) before any chunk generates. Off leaves terrain
/// byte-identical; columns of 90 m or more never take the ramp, so they are
/// unchanged either way.
static LOW_HILL_LEDGES_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Tighten tilted benches and steepen the dip on 25-90 m hills (startup only).
pub fn set_tilted_low_hill_ledges(on: bool) {
    LOW_HILL_LEDGES_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn low_hill_ledges_enabled() -> bool {
    LEDGES_FORCE.with(|f| f.get()).unwrap_or_else(|| LOW_HILL_LEDGES_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the low-hill ledge switch on this thread (A/B probes).
    static LEDGES_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with low-hill ledges forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_low_hill_ledges<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = LEDGES_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    LEDGES_FORCE.with(|c| c.set(prev));
    out
}

/// Gate 737 low-hill ramp present on this generator (ledges can apply).
pub(super) fn low_ramp_active(generator: u32) -> bool { low_ramp(generator) }

/// Low-hill ledges: base dip on the ramp (0.30 by default) and the fine bench
/// scale (10.5 m over the 17 m cycle) where the slope exceeds `LEDGE_SLOPE`.
const LEDGE_DIP: f64 = 0.45;
const LEDGE_FINE_SCALE: f64 = 10.5 / 17.0;
const LEDGE_SLOPE: f64 = 0.20;

/// Exposure slope at full low-hill share: the fine 17 m ledges and the 51 m
/// bands both reach full exposure (0.4 left the ledges at about 0.6, too
/// faint to stand a riser above slope 1 on gentle hills). Gate 737 only.
const LOW_HILL_EXPOSURE: f64 = 0.55;

pub(super) fn column(seed: u32, p: DVec3, collision: f64, relief: f64) -> Column {
    column_gated(seed, p, collision, relief, false, false)
}

/// `column` with gate 737's low-hill ramp when `low` (see `belt`) and gate
/// 740's fault throw when `faults`.
fn column_gated(seed: u32, p: DVec3, collision: f64, relief: f64, low: bool, faults: bool) -> Column {
    let (belt, dip) = belt(seed, p, collision, relief, low);
    if belt <= 0.0 {
        return Column { fold: 0.0, belt, shown: false, throw: 0.0, crush: None, dip_dir: DVec3::ZERO, exposure_floor: 0.0, joint: 0.0, ledges: false, warp: None, fault_gap: None, resist: None, notch: 0.0, facet: 0.0 };
    }
    // Dither the belt edge over half a kilometre, not per voxel.
    let shown = belt >= 1.0 || belt > super::noise(seed, p / 140.0, 736_023);
    // Low-hill ledges: the ramp's 0.3 base dip rises to 0.45, keeping the same
    // blend to the full dip (`dip = 0.3 + 0.7 * full / hill`). Rock lookups and
    // benches share this fold, so it cannot depend on the bench slope.
    let ledges = dip < 1.0 && low_hill_ledges_enabled();
    let fold_dip = if ledges { LEDGE_DIP + (1.0 - LEDGE_DIP) * ((dip - 0.3) / 0.7) } else { dip };
    // Fault rotation: each gate 740 fault block samples the fold turned 4-7
    // degrees about its own centre line; off, older generators and off-belt
    // columns keep the plain fold.
    let rotated = if faults && shown && fault_rotation_enabled() { Some(block_rotation(seed, p)) } else { None };
    let raw = match rotated { Some(r) => r.fold, None => fold(seed, p) };
    let fold = if fold_dip == 1.0 { raw } else { raw * fold_dip };
    let (throw, crush) = if faults && shown { fault_throw(seed, p) } else { (0.0, None) };
    let dip_dir = match rotated {
        Some(r) => rotate_about(dip_direction(seed, r.at), p.normalize_or(DVec3::Y), r.angle).normalize_or(DVec3::ZERO),
        None if faults && shown => dip_direction(seed, p),
        None => DVec3::ZERO,
    };
    // `dip < 1` only where the gate 737 ramp outweighs the steep package.
    let exposure_floor = if dip < 1.0 { LOW_HILL_EXPOSURE * belt * (1.0 - dip) / 0.7 } else { 0.0 };
    let joint = if joints_enabled() && dip_dir != DVec3::ZERO { joint_shift(seed, p, dip_dir) } else { 0.0 };
    let warp = if shown && bed_thickness_enabled() { Some(seed) } else { None };
    let fault_gap = if faults && shown && fault_recess_enabled() { fault_gap(seed, p) } else { None };
    let resist = if shown && bed_resistance_enabled() { Some(seed) } else { None };
    let notch = if shown && dip_joints_enabled() {
        let dir = if dip_dir != DVec3::ZERO { dip_dir } else { dip_direction(seed, p) };
        if dir != DVec3::ZERO { dip_notch(seed, p, dir) } else { 0.0 }
    } else {
        0.0
    };
    let facet = if shown && flatiron_facets_enabled() {
        let dir = if dip_dir != DVec3::ZERO { dip_dir } else { dip_direction(seed, p) };
        if dir != DVec3::ZERO { flatiron_gully(seed, p, dir) } else { 0.0 }
    } else {
        0.0
    };
    Column { fold, belt, shown, throw, crush, dip_dir, exposure_floor, joint, ledges, warp, fault_gap, resist, notch, facet }
}

/// Mean strike-joint spacing and the jitter either side, metres: joint blocks
/// run 5-13 m along the strike, so several steps fall within 64 m.
const JOINT_CELL_M: f64 = 9.0;
const JOINT_JITTER_M: f64 = 2.0;
/// Largest bed-coordinate shift of one joint block either way, metres.
const JOINT_SHIFT_M: f64 = 3.5;

/// Gate 740: bed-coordinate shift of the strike-joint block holding `p`. The
/// strike is horizontal and normal to the dip; joints cut across it at seeded
/// spacing and each block carries its own seeded shift.
fn joint_shift(seed: u32, p: DVec3, dip_dir: DVec3) -> f64 {
    let up = p.normalize_or(DVec3::Y);
    let strike = up.cross(dip_dir).normalize_or(DVec3::ZERO);
    if strike == DVec3::ZERO { return 0.0; }
    let u = p.dot(strike);
    let joint = |k: i64| (k as f64 + 0.5) * JOINT_CELL_M + (fault_hash(seed, 13, k) * 2.0 - 1.0) * JOINT_JITTER_M;
    let mut k = (u / JOINT_CELL_M).floor() as i64;
    if u >= joint(k) { k += 1; }
    (fault_hash(seed, 14, k) * 2.0 - 1.0) * JOINT_SHIFT_M
}

/// Strike-joint switch; off by default. Set once at startup (`--tilted-joints`)
/// before any chunk generates. Off leaves terrain byte-identical; only gate 740
/// columns carry a dip direction, so older generators never step.
static JOINTS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Step tilted bench edges along strike joints (startup only).
pub fn set_tilted_joints(on: bool) {
    JOINTS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn joints_enabled() -> bool {
    JOINTS_FORCE.with(|f| f.get()).unwrap_or_else(|| JOINTS_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the strike-joint switch on this thread (A/B probes).
    static JOINTS_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with strike joints forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_tilted_joints<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = JOINTS_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    JOINTS_FORCE.with(|c| c.set(prev));
    out
}

/// Scarp cover-stripping switch; off by default. Set once at startup
/// (`--tilted-scarp-exposure`) before any chunk generates. Off leaves terrain
/// byte-identical; only gate 740 columns carry a dip direction.
static SCARP_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Strip cover at lower slopes on scarps cutting across tilted beds (startup only).
pub fn set_tilted_scarp_exposure(on: bool) {
    SCARP_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub(super) fn scarp_exposure_enabled() -> bool {
    SCARP_ON.load(std::sync::atomic::Ordering::Relaxed)
}

/// Gate 740: how far `downslope` faces up-dip, across the beds. 0 on dip
/// slopes and strike faces (dot with the dip direction at least -0.2), rising
/// linearly to 1 on a full scarp (dot -0.6 or less). 0 without a dip.
pub(super) fn scarp_exposure(col: &Column, downslope: DVec3) -> f64 {
    if col.dip_dir == DVec3::ZERO { return 0.0; }
    let d = downslope.normalize_or(DVec3::ZERO);
    if d == DVec3::ZERO { return 0.0; }
    ((-0.2 - d.dot(col.dip_dir)) / 0.4).clamp(0.0, 1.0)
}

thread_local! {
    /// Downhill direction of the last shaped ground on this thread, handed
    /// from the ground solve to the cover rule of the same column.
    static SCARP_DOWNSLOPE: std::cell::Cell<DVec3> = const { std::cell::Cell::new(DVec3::ZERO) };
    /// (scarp samples, scarp samples left bare) while a probe counts.
    static SCARP_COUNT: std::cell::Cell<Option<(u32, u32)>> = const { std::cell::Cell::new(None) };
}

pub(super) fn publish_downslope(d: DVec3) {
    SCARP_DOWNSLOPE.with(|c| c.set(d));
}

pub(super) fn take_downslope() -> DVec3 {
    SCARP_DOWNSLOPE.with(|c| c.replace(DVec3::ZERO))
}

/// Record one scarp-facing cover sample and whether it was left bare.
pub(super) fn scarp_count_note(bare: bool) {
    SCARP_COUNT.with(|c| if let Some((n, b)) = c.get() { c.set(Some((n + 1, b + u32::from(bare)))); });
}

/// Start counting scarp cover samples on this thread (read-only probes).
pub(super) fn scarp_count_begin() {
    SCARP_COUNT.with(|c| c.set(Some((0, 0))));
}

/// Stop counting and return (scarp samples, bare scarp samples).
pub(super) fn scarp_count_end() -> (u32, u32) {
    SCARP_COUNT.with(|c| c.take()).unwrap_or((0, 0))
}

thread_local! {
    /// Bench samples that took a strike-joint step while a probe counts.
    static JOINT_COUNT: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// Start counting joint-stepped bench samples on this thread (read-only probes).
pub(super) fn joint_count_begin() {
    JOINT_COUNT.with(|c| c.set(Some(0)));
}

/// Stop counting and return the joint-stepped bench samples.
pub(super) fn joint_count_end() -> u32 {
    JOINT_COUNT.with(|c| c.take()).unwrap_or(0)
}

/// Per-gate tally of the dip-joint notch rule over probed bench samples:
/// every bench, those inside a notch band, those also with a riser over 3 m,
/// and those whose raised lip was actually cut. `riser_max_dm` is the tallest
/// bench amplitude seen, in decimetres.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NotchTally {
    pub benches: u32,
    pub in_band: u32,
    pub tall: u32,
    pub cut: u32,
    pub riser_max_dm: u32,
}

thread_local! {
    /// Dip-joint notch gate tally while a probe counts.
    static NOTCH_TALLY: std::cell::Cell<Option<NotchTally>> = const { std::cell::Cell::new(None) };
}

/// Start tallying the dip-joint notch gates on this thread (read-only probes).
pub(super) fn notch_tally_begin() {
    NOTCH_TALLY.with(|c| c.set(Some(NotchTally::default())));
}

/// Stop tallying and return the dip-joint notch gate counts.
pub(super) fn notch_tally_end() -> NotchTally {
    NOTCH_TALLY.with(|c| c.take()).unwrap_or_default()
}

/// Gate 740: horizontal down-dip unit vector at `p`, from the analytic
/// gradient of `fold` (same axes and terms, no second solve of the height).
/// Beds stand at `elevation = s - fold`, so they descend where `fold` rises.
fn dip_direction(seed: u32, p: DVec3) -> DVec3 {
    let (a, b, c) = (axis(seed, 1), axis(seed, 2), axis(seed, 3));
    let ta = p.dot(a) / 610.0 + 1.3 * (p.dot(b) / 940.0).sin();
    let ga = a / 610.0 + b * (1.3 * (p.dot(b) / 940.0).cos() / 940.0);
    let tb = p.dot(b) / 270.0 + p.dot(c) / 390.0 + 2.0;
    let gb = b / 270.0 + c / 390.0;
    let tc = p.dot(c) / 61.0 - p.dot(a) / 83.0;
    let gc = c / 61.0 - a / 83.0;
    let g = ga * (280.0 * ta.cos()) + gb * (90.0 * tb.cos()) + gc * (14.0 * tc.cos());
    let up = p.normalize_or(DVec3::Y);
    (g - up * g.dot(up)).normalize_or(DVec3::ZERO)
}

/// Unit strike of the tilted beds at `p` (horizontal, normal to the dip):
/// the column's dip where it has one, else the seeded dip field. Zero
/// where the dip is undefined.
pub(super) fn strike_at(seed: u32, col: &Column, p: DVec3) -> DVec3 {
    let dip = if col.dip_dir != DVec3::ZERO { col.dip_dir } else { dip_direction(seed, p) };
    p.normalize_or(DVec3::Y).cross(dip).normalize_or(DVec3::ZERO)
}

/// Mean fault spacing along a set's axis and the jitter either side, metres:
/// neighbouring faults lie 180-600 m apart.
const FAULT_CELL_M: f64 = 390.0;
const FAULT_JITTER_M: f64 = 105.0;
/// Half width of the crush band at a fault plane, metres.
const FAULT_CRUSH_HALF_M: f64 = 0.5;

fn fault_hash(seed: u32, salt: u32, cell: i64) -> f64 {
    let mut x = u64::from(seed) ^ (u64::from(salt) << 32) ^ (cell as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    (x >> 11) as f64 / (1u64 << 53) as f64
}

/// Offset of fault block `b` of one set: signs alternate block to block and
/// each block carries 1-6 m, so every fault throws 2-12 m.
fn block_offset(seed: u32, salt: u32, b: i64) -> f64 {
    let m = 1.0 + 5.0 * fault_hash(seed, salt ^ 0x5A5A, b);
    if b.rem_euclid(2) == 0 { m } else { -m }
}

/// Smallest and largest per-block fold rotation, radians (4-7 degrees).
const FAULT_ROTATION_MIN: f64 = 4.0 * std::f64::consts::PI / 180.0;
const FAULT_ROTATION_SPAN: f64 = 3.0 * std::f64::consts::PI / 180.0;

/// Fold rotation switch; off by default. Set once at startup
/// (`--tilted-fault-rotation`) before any chunk generates. No generator gate:
/// off leaves terrain byte-identical, and only gate 740 columns rotate.
static FAULT_ROTATION_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Turn the fold 4-7 degrees per gate 740 fault block (startup only).
pub fn set_tilted_fault_rotation(on: bool) {
    FAULT_ROTATION_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn fault_rotation_enabled() -> bool {
    ROTATION_FORCE.with(|f| f.get()).unwrap_or_else(|| FAULT_ROTATION_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the fault rotation switch on this thread (A/B probes).
    static ROTATION_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with fault rotation forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_fault_rotation<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = ROTATION_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    ROTATION_FORCE.with(|c| c.set(prev));
    out
}

/// Fold of a rotated fault block: the lift, the point it was sampled at and
/// the block's angle (radians, signed).
#[derive(Clone, Copy)]
struct BlockFold {
    fold: f64,
    at: DVec3,
    angle: f64,
}

/// Signed rotation of fault block `b` of the first fault set: alternating
/// sign, 4-7 degrees from `fault_hash`, sign from `block_offset`.
fn block_angle(seed: u32, b: i64) -> f64 {
    let m = FAULT_ROTATION_MIN + FAULT_ROTATION_SPAN * fault_hash(seed, 15, b);
    if block_offset(seed, 11, b) >= 0.0 { m } else { -m }
}

/// Metres along the main fold axis per radian of fold phase.
const FOLD_PHASE_SCALE_M: f64 = 610.0;

/// Signed fold-phase offset of fault block `b` (radians, 4-7 degrees): its
/// own hash, sign alternating block to block so neighbours disagree.
fn block_phase(seed: u32, b: i64) -> f64 {
    let m = FAULT_ROTATION_MIN + FAULT_ROTATION_SPAN * fault_hash(seed, 16, b);
    if b.rem_euclid(2) == 0 { m } else { -m }
}

/// Rodrigues rotation of `v` by `angle` about the unit axis `k`.
fn rotate_about(v: DVec3, k: DVec3, angle: f64) -> DVec3 {
    let (s, c) = angle.sin_cos();
    v * c + k.cross(v) * s + k * (k.dot(v) * (1.0 - c))
}

/// Gate 740: fold at `p` with its fault block (first fault set, 180-600 m)
/// turned about the block's centre line in the local tangent plane and slid
/// along the fold axis by its own 4-7 degree fold-phase offset. Within
/// `FAULT_CRUSH_HALF_M` of a fault plane the lift blends halfway toward the
/// neighbour block's, so the fault carries the step. Pure in seed and position.
fn block_rotation(seed: u32, p: DVec3) -> BlockFold {
    let salt = 11u32;
    let a = axis(seed, salt);
    let up = p.normalize_or(DVec3::Y);
    let a_t = (a - up * a.dot(up)).normalize_or(DVec3::ZERO);
    let u = p.dot(a);
    // Fold-phase offset: the block also slides along the main fold axis by
    // its own seeded 4-7 degrees of `main_phase` (610 m per radian).
    let fa = axis(seed, 1);
    let fa_t = (fa - up * fa.dot(up)).normalize_or(DVec3::ZERO);
    let fault = |k: i64| (k as f64 + 0.5) * FAULT_CELL_M + (fault_hash(seed, salt, k) * 2.0 - 1.0) * FAULT_JITTER_M;
    let mut k = (u / FAULT_CELL_M).floor() as i64;
    if u >= fault(k) { k += 1; }
    let sample = |b: i64| -> BlockFold {
        let centre = 0.5 * (fault(b - 1) + fault(b));
        let d = a_t * (u - centre);
        let angle = block_angle(seed, b);
        let at = p + rotate_about(d, up, angle) - d + fa_t * (block_phase(seed, b) * FOLD_PHASE_SCALE_M);
        BlockFold { fold: fold(seed, at), at, angle }
    };
    let here = sample(k);
    let (d_lo, d_hi) = (u - fault(k - 1), fault(k) - u);
    let (near, d) = if d_lo <= d_hi { (k - 1, d_lo) } else { (k + 1, d_hi) };
    if d >= FAULT_CRUSH_HALF_M || a_t == DVec3::ZERO { return here; }
    let w = 0.5 * (1.0 - d.max(0.0) / FAULT_CRUSH_HALF_M);
    let other = sample(near);
    BlockFold { fold: here.fold + (other.fold - here.fold) * w, ..here }
}

/// Gate 740: piecewise-constant throw from two seeded fault sets on the bed
/// coordinate at `p`, plus the alternative throw inside a crush band when the
/// other side holds the softer bed there. Pure function of seed and position.
fn fault_throw(seed: u32, p: DVec3) -> (f64, Option<f64>) {
    let mut sides = [(0.0, 0.0); 2];
    for (i, salt) in [11u32, 12].into_iter().enumerate() {
        let u = p.dot(axis(seed, salt));
        let fault = |k: i64| (k as f64 + 0.5) * FAULT_CELL_M + (fault_hash(seed, salt, k) * 2.0 - 1.0) * FAULT_JITTER_M;
        let mut k = (u / FAULT_CELL_M).floor() as i64;
        if u >= fault(k) { k += 1; }
        // Block k lies between fault k-1 and fault k.
        let here = block_offset(seed, salt, k);
        let (d_lo, d_hi) = (u - fault(k - 1), fault(k) - u);
        let other = if d_lo <= FAULT_CRUSH_HALF_M { block_offset(seed, salt, k - 1) }
            else if d_hi <= FAULT_CRUSH_HALF_M { block_offset(seed, salt, k + 1) }
            else { here };
        sides[i] = (here, other);
    }
    let throw = sides[0].0 + sides[1].0;
    // `bed_coord` picks the softer side per height inside the band.
    let crush = [sides[0].1 + sides[1].0, sides[0].0 + sides[1].1].into_iter().find(|&alt| alt != throw);
    (throw, crush)
}

/// Gate 740 probe stat: planes of both fault sets inside a 1 km window
/// centred on `p` along each set's axis. Every plane throws 2-12 m, so each
/// is a bed contact step. Read-only; pure in seed and position.
pub(super) fn fault_contacts_per_km(seed: u32, p: DVec3) -> u32 {
    let mut n = 0u32;
    for salt in [11u32, 12] {
        let u = p.dot(axis(seed, salt));
        let fault = |k: i64| (k as f64 + 0.5) * FAULT_CELL_M + (fault_hash(seed, salt, k) * 2.0 - 1.0) * FAULT_JITTER_M;
        let k0 = ((u - 500.0) / FAULT_CELL_M).floor() as i64 - 1;
        let k1 = ((u + 500.0) / FAULT_CELL_M).floor() as i64 + 1;
        n += (k0..=k1).filter(|&k| (fault(k) - u).abs() < 500.0).count() as u32;
    }
    n
}

/// Bed coordinate at an elevation on a solved column. The crush band takes
/// whichever side holds the softer bed at this height.
fn bed_coord(col: &Column, elevation: f64) -> f64 {
    let s = elevation + col.fold;
    if col.throw == 0.0 && col.crush.is_none() { return warp_bed(col, s); }
    let main = warp_bed(col, s + col.throw);
    match col.crush {
        Some(alt) => {
            let other = warp_bed(col, s + alt);
            if strata::bed(other).resist < strata::bed(main).resist { other } else { main }
        }
        None => main,
    }
}

/// Bed-thickness warp cell along the bed coordinate, metres: not a multiple of
/// the 17/51/153 m bed cycles, so the stretch drifts across them.
const BED_WARP_CELL_M: f64 = 37.0;
/// Break point inside a cell as a share of it; with factors 0.55-1.6 the
/// second leg keeps a slope of 0.6-1.3.
const BED_WARP_BREAK: f64 = 0.4;

/// Monotone, continuous piecewise-linear warp of the bed coordinate: each
/// 37 m cell maps onto itself, its first 40% stretched by a seeded factor of
/// 0.55-1.6 and the rest compressed to match, so beds thin and thicken while
/// every lookup through `bed_coord` (benches, `rock_at`, `same_formation`,
/// `formation_contact`) sees the same warped coordinate.
fn bed_warp(seed: u32, s: f64) -> f64 {
    let k = (s / BED_WARP_CELL_M).floor();
    let base = k * BED_WARP_CELL_M;
    let u = s - base;
    let f = 0.55 + 1.05 * fault_hash(seed, 19, k as i64);
    let b = BED_WARP_BREAK * BED_WARP_CELL_M;
    if u < b { base + f * u } else { base + f * b + (u - b) * (BED_WARP_CELL_M - f * b) / (BED_WARP_CELL_M - b) }
}

fn warp_bed(col: &Column, s: f64) -> f64 {
    match col.warp { Some(seed) => bed_warp(seed, s), None => s }
}

/// Bed-thickness switch; off by default. Set once at startup
/// (`--tilted-bed-thickness`) before any chunk generates. No new gate: off
/// leaves terrain byte-identical.
static BED_THICKNESS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Vary tilted bed thickness with a seeded warp (startup only).
pub fn set_tilted_bed_thickness(on: bool) {
    BED_THICKNESS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn bed_thickness_enabled() -> bool {
    BED_THICKNESS_FORCE.with(|f| f.get()).unwrap_or_else(|| BED_THICKNESS_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the bed-thickness switch on this thread (A/B probes).
    static BED_THICKNESS_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with the bed-thickness warp forced on or off on this thread only,
/// then restore the previous override. Callers must sample uncached columns.
#[allow(dead_code)]
pub(super) fn with_bed_thickness<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = BED_THICKNESS_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    BED_THICKNESS_FORCE.with(|c| c.set(prev));
    out
}

/// Bed-resistance switch; off by default. Set once at startup
/// (`--tilted-bed-resistance`) before any chunk generates. No new gate: off
/// leaves terrain byte-identical.
static BED_RESISTANCE_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Scale tilted bench risers by a seeded per-bed resistance (startup only).
pub fn set_tilted_bed_resistance(on: bool) {
    BED_RESISTANCE_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn bed_resistance_enabled() -> bool {
    BED_RESISTANCE_FORCE.with(|f| f.get()).unwrap_or_else(|| BED_RESISTANCE_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the bed-resistance switch on this thread (A/B probes).
    static BED_RESISTANCE_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with per-bed resistance forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_bed_resistance<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = BED_RESISTANCE_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    BED_RESISTANCE_FORCE.with(|c| c.set(prev));
    out
}

/// Bed cell along the bench bed coordinate, metres (the fine 17 m cycle).
const BED_RESIST_CELL_M: f64 = 17.0;
/// Resistance below which a bed's tread recesses, and the deepest recess.
const BED_RESIST_SOFT: f64 = 0.35;
const BED_RESIST_RECESS_M: f64 = 0.75;

/// Seeded resistance 0..1 of the integer bed index along the bed coordinate.
fn bed_resistance(seed: u32, bed: i64) -> f64 {
    fault_hash(seed, 21, bed)
}

/// Bed-thickness cycle switch; off by default. Set once at startup
/// (`--tilted-bed-thickness-cycle`) before any chunk generates. No new gate:
/// off leaves terrain byte-identical.
static BED_CYCLE_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Cycle tilted bench bed thickness over 12-bed packages on gate 737 low
/// hills (startup only).
pub fn set_tilted_bed_thickness_cycle(on: bool) {
    BED_CYCLE_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn bed_cycle_enabled() -> bool {
    BED_CYCLE_FORCE.with(|f| f.get()).unwrap_or_else(|| BED_CYCLE_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the bed-thickness cycle switch on this thread (A/B probes).
    static BED_CYCLE_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with the bed-thickness cycle forced on or off on this thread only,
/// then restore the previous override. Callers must sample uncached columns.
pub(super) fn with_bed_thickness_cycle<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = BED_CYCLE_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    BED_CYCLE_FORCE.with(|c| c.set(prev));
    out
}

/// Beds per stratigraphic package and the nominal bed (the fine bench cycle).
const BED_CYCLE_BEDS: usize = 12;
const BED_CYCLE_BED_M: f64 = 17.0;
/// Thinnest and thickest bed multipliers across one package.
const BED_CYCLE_MIN: f64 = 0.55;
const BED_CYCLE_MAX: f64 = 1.75;

/// Thickness multiplier of bed `i` in its package: a raised cosine from
/// 0.55x (thin-bedded interval) to 1.75x (thick cliff-forming ledge).
fn bed_cycle_factor(i: usize) -> f64 {
    let t = (i as f64 + 0.5) / BED_CYCLE_BEDS as f64;
    BED_CYCLE_MIN + (BED_CYCLE_MAX - BED_CYCLE_MIN) * (0.5 - 0.5 * (t * std::f64::consts::TAU).cos())
}

/// Monotone, continuous piecewise-linear warp of the bench bed coordinate:
/// physical bed `i` of each package spans `17 m x factor(i)` and maps onto
/// one nominal 17 m bed, so the bench cycles read thin and thick beds in turn.
fn bed_cycle_warp(s: f64) -> f64 {
    let mut package_m = 0.0;
    for i in 0..BED_CYCLE_BEDS { package_m += BED_CYCLE_BED_M * bed_cycle_factor(i); }
    if package_m <= 0.0 { return s; }
    let c = (s / package_m).floor();
    let mut u = s - c * package_m;
    let mut out = c * BED_CYCLE_BED_M * BED_CYCLE_BEDS as f64;
    for i in 0..BED_CYCLE_BEDS {
        let t = BED_CYCLE_BED_M * bed_cycle_factor(i);
        if u < t || i + 1 == BED_CYCLE_BEDS {
            return out + BED_CYCLE_BED_M * (u / t).min(1.0);
        }
        u -= t;
        out += BED_CYCLE_BED_M;
    }
    out
}

pub(super) fn bench_skipped(footprint: f64, open: f64) -> bool {
    open.clamp(0.0, 1.0) <= 0.0 || footprint >= 540.0
}

pub(super) fn bench_at(col: &Column, top: f64, footprint: f64, slope: f64, open: f64) -> f64 {
    let open = open.clamp(0.0, 1.0);
    if open <= 0.0 || footprint >= 540.0 { return 0.0; }
    let w = open * col.belt;
    if w <= 0.0 { return 0.0; }
    // Fault-aligned switch: benches follow the faulted bed coordinate (gate 740
    // throw and crush; equal to `top + fold` on unfaulted columns).
    let faulted = fault_bench_enabled();
    let s = if faulted { bed_coord(col, top) } else { warp_bed(col, top + col.fold) };
    let s = if col.joint != 0.0 { s + col.joint } else { s };
    // Bed-thickness cycling: gate 737 low-hill columns only (`exposure_floor`
    // is zero elsewhere); off leaves `s` untouched.
    let s = if col.exposure_floor > 0.0 && col.shown && bed_cycle_enabled() { bed_cycle_warp(s) } else { s };
    let fine = if col.ledges && slope > LEDGE_SLOPE { LEDGE_FINE_SCALE } else { 1.0 };
    let slope = if col.exposure_floor > 0.0 { slope.max(col.exposure_floor) } else { slope };
    let mut lift = 0.0;
    let mut amp = 0.0;
    // (scale, fade start, fade end, weight, slope where it starts, slope where it is full)
    for (k, f0, f1, weight, s0, s1, shift) in [
        (fine, 20.0, 60.0, 0.6, 0.22, 0.55, 0.0),
        (3.0, 60.0, 180.0, 1.0, 0.12, 0.40, 7.3),
        (9.0, 180.0, 540.0, 0.8, 0.06, 0.25, 29.1),
    ] {
        let fade = 1.0 - smooth(f0, f1, footprint);
        let exposed = smooth(s0, s1, slope);
        if fade * exposed <= 0.0 { continue; }
        lift += k * strata::bench(s / k + shift) * weight * fade * exposed;
        amp += k * weight * fade * exposed;
    }
    // Per-bed resistance: hard beds stand as taller risers (x0.6-1.6), soft
    // beds (r < 0.35) recess their tread up to 0.75 m; clamped to the bench
    // amplitude. Off (`resist` is `None`) leaves the lift untouched.
    if let Some(seed) = col.resist
        && amp > 0.0
    {
        let r = bed_resistance(seed, (s / BED_RESIST_CELL_M).floor() as i64);
        lift *= 0.6 + r;
        if r < BED_RESIST_SOFT {
            lift -= (BED_RESIST_RECESS_M * (BED_RESIST_SOFT - r) / BED_RESIST_SOFT).min(amp);
        }
        lift = lift.clamp(-amp, amp);
    }
    // Fine bedding partings: a 4.5 m ledge harmonic on steep near-field scarps,
    // faded to zero by a 2 m footprint so far chunks are unchanged. Off by default.
    if footprint < FINE_PARTING_FADE_END && slope >= FINE_PARTING_SLOPE && fine_partings_enabled() {
        let fade = 1.0 - smooth(FINE_PARTING_FADE_END * 0.5, FINE_PARTING_FADE_END, footprint);
        let exposed = smooth(FINE_PARTING_SLOPE, FINE_PARTING_SLOPE + 0.25, slope);
        let phase = (s / FINE_PARTING_CYCLE_M + 0.37) * std::f64::consts::TAU;
        lift += FINE_PARTING_AMP_M * phase.sin() * fade * exposed;
    }
    // Fine micro-steps: bare near-field rock flattens into treads quantized to
    // 3 m beds, each bed's riser 1-3 m. Off by default.
    if footprint < FINE_STEP_FADE_END && slope >= FINE_STEP_SLOPE && fine_steps_enabled() {
        lift += fine_step_lift(s, footprint, slope);
    }
    // Crush bands recess: damp the lift of the shattered rock at a fault plane.
    if faulted && col.crush.is_some() { lift *= FAULT_CRUSH_DAMP; }
    // Dip-joint notch: lower the raised lip by up to 0.35 of the riser where
    // the riser exceeds 3 m; treads below the mid line stay put.
    NOTCH_TALLY.with(|c| if let Some(mut t) = c.get() {
        t.benches = t.benches.saturating_add(1);
        t.riser_max_dm = t.riser_max_dm.max((amp * 10.0).round().clamp(0.0, f64::from(u32::MAX)) as u32);
        if col.notch > 0.0 {
            t.in_band = t.in_band.saturating_add(1);
            if amp > DIP_NOTCH_MIN_RISER_M {
                t.tall = t.tall.saturating_add(1);
                if lift > 0.0 { t.cut = t.cut.saturating_add(1); }
            }
        }
        c.set(Some(t));
    });
    let mut notched = false;
    if col.notch > 0.0 && amp > DIP_NOTCH_MIN_RISER_M && lift > 0.0 {
        lift -= (DIP_NOTCH_DROP * amp * col.notch).min(lift);
        notched = true;
    }
    if (col.joint != 0.0 && lift != 0.0) || notched {
        JOINT_COUNT.with(|c| if let Some(n) = c.get() { c.set(Some(n.saturating_add(1))); });
    }
    lift * w
}

/// Fine bedding-parting harmonic: cycle along the bed coordinate, peak lift,
/// footprint where it has faded to zero and the slope where it starts.
const FINE_PARTING_CYCLE_M: f64 = 4.5;
const FINE_PARTING_AMP_M: f64 = 0.55;
const FINE_PARTING_FADE_END: f64 = 2.0;
const FINE_PARTING_SLOPE: f64 = 0.45;

/// Fine bedding-parting switch; off by default. Set once at startup
/// (`--tilted-fine-partings`) before any chunk generates. No generator gate:
/// off leaves terrain byte-identical.
static FINE_PARTINGS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add 4.5 m bedding-parting ledges on steep near-field tilted scarps (startup only).
pub fn set_tilted_fine_partings(on: bool) {
    FINE_PARTINGS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn fine_partings_enabled() -> bool {
    FINE_PARTINGS_FORCE.with(|f| f.get()).unwrap_or_else(|| FINE_PARTINGS_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the fine-partings switch on this thread (A/B probes).
    static FINE_PARTINGS_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with fine bedding partings forced on or off on this thread only,
/// then restore the previous override. Callers must sample uncached columns.
pub(super) fn with_fine_partings<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = FINE_PARTINGS_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    FINE_PARTINGS_FORCE.with(|c| c.set(prev));
    out
}

/// Fine micro-steps: bed cell along the structural height, riser range,
/// footprint where they have faded to zero and the slope where they start.
const FINE_STEP_BED_M: f64 = 3.0;
const FINE_STEP_MIN_M: f64 = 1.0;
const FINE_STEP_SPAN_M: f64 = 2.0;
const FINE_STEP_FADE_END: f64 = 2.0;
const FINE_STEP_SLOPE: f64 = 0.35;

/// Bed-quantized micro-step lift at bed coordinate `s` (`top + fold`): within
/// each 3 m bed the ground is pulled toward the bed's mid height by a seeded
/// share, so treads flatten and a 1-3 m riser stands at each bed boundary.
fn fine_step_lift(s: f64, footprint: f64, slope: f64) -> f64 {
    let bed = (s / FINE_STEP_BED_M).floor();
    let riser = FINE_STEP_MIN_M + FINE_STEP_SPAN_M * fault_hash(0x0736, 66, bed as i64);
    let tread = (bed + 0.5) * FINE_STEP_BED_M - s;
    let fade = 1.0 - smooth(FINE_STEP_FADE_END * 0.5, FINE_STEP_FADE_END, footprint);
    let exposed = smooth(FINE_STEP_SLOPE, FINE_STEP_SLOPE + 0.25, slope);
    tread * (riser / FINE_STEP_BED_M) * fade * exposed
}

/// Fine micro-step switch; off by default. Set once at startup
/// (`--tilted-fine-steps`) before any chunk generates. No generator gate:
/// off leaves terrain byte-identical (gates 736/737).
static FINE_STEPS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Add 1-3 m bed-quantized micro-steps on bare near-field tilted rock (startup only).
pub fn set_tilted_fine_steps(on: bool) {
    FINE_STEPS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn fine_steps_enabled() -> bool {
    FINE_STEPS_FORCE.with(|f| f.get()).unwrap_or_else(|| FINE_STEPS_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the fine micro-step switch on this thread (A/B probes).
    static FINE_STEPS_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with fine micro-steps forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_fine_steps<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = FINE_STEPS_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    FINE_STEPS_FORCE.with(|c| c.set(prev));
    out
}

/// Bench lift kept inside a fault crush band when fault-aligned benches are on.
const FAULT_CRUSH_DAMP: f64 = 0.3;

/// Fault-aligned bench switch; off by default. Set once at startup
/// (`--tilted-fault-bench`) before any chunk generates. No generator gate:
/// off leaves terrain byte-identical, and only gate 740 columns carry faults.
static FAULT_BENCH_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Make tilted benches follow faulted beds and recess crush bands (startup only).
pub fn set_tilted_fault_bench(on: bool) {
    FAULT_BENCH_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn fault_bench_enabled() -> bool {
    FAULT_BENCH_FORCE.with(|f| f.get()).unwrap_or_else(|| FAULT_BENCH_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the fault-aligned bench switch on this thread (A/B probes).
    static FAULT_BENCH_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with fault-aligned benches forced on or off on this thread only,
/// then restore the previous override. Callers must sample uncached columns.
pub(super) fn with_fault_bench<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = FAULT_BENCH_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    FAULT_BENCH_FORCE.with(|c| c.set(prev));
    out
}

/// Gate 737: `bench` with the tread moved to the nearest bed contact within
/// 2 m, so a riser exposes one bed. `snap` carries the generator for the rock
/// lookup; `None` (generator 736) returns the plain lift unchanged.
#[allow(clippy::too_many_arguments)]
pub(super) fn bench_snapped(seed: u32, p: DVec3, top: f64, footprint: f64, collision: f64, relief: f64,
    slope: f64, open: f64, snap: Option<u32>) -> f64 {
    if bench_skipped(footprint, open) { return 0.0; }
    let col = column_gated(seed, p, collision, relief, snap.is_some_and(low_ramp),
        snap.is_some_and(engine_voxel::uses_thin_interbeds));
    bench_snapped_at(seed, &col, top, footprint, slope, open, snap)
}

/// Deepest crush-zone recess, metres, and the half widths it spans: 0.5 m
/// (`FAULT_CRUSH_HALF_M`) at slope 0.2 widening to 3 m at slope 0.6.
const RECESS_DEPTH_M: f64 = 1.2;
const RECESS_HALF_MAX_M: f64 = 3.0;

/// Fault recess switch; off by default. Set once at startup
/// (`--tilted-fault-recess`) before any chunk generates. No generator gate:
/// off leaves terrain byte-identical, and only gate 740 columns carry faults.
static FAULT_RECESS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Lower the ground along tilted fault crush zones (startup only).
pub fn set_tilted_fault_recess(on: bool) {
    FAULT_RECESS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub(super) fn fault_recess_enabled() -> bool {
    FAULT_RECESS_FORCE.with(|f| f.get()).unwrap_or_else(|| FAULT_RECESS_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the fault recess switch on this thread (A/B probes).
    static FAULT_RECESS_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// Bench samples lowered by a fault recess while a probe counts.
    static RECESS_COUNT: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with the fault recess forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_fault_recess<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = FAULT_RECESS_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    FAULT_RECESS_FORCE.with(|c| c.set(prev));
    out
}

/// Start counting fault-recessed bench samples on this thread (read-only probes).
pub(super) fn recess_count_begin() {
    RECESS_COUNT.with(|c| c.set(Some(0)));
}

/// Stop counting and return the fault-recessed bench samples.
pub(super) fn recess_count_end() -> u32 {
    RECESS_COUNT.with(|c| c.take()).unwrap_or(0)
}

/// Distance from `p` to the nearest plane of either gate 740 fault set, when
/// within `RECESS_HALF_MAX_M`, and a depth share of 0.4-1.0 seeded per fault.
fn fault_gap(seed: u32, p: DVec3) -> Option<(f64, f64)> {
    let mut best: Option<(f64, f64)> = None;
    for salt in [11u32, 12] {
        let u = p.dot(axis(seed, salt));
        let fault = |k: i64| (k as f64 + 0.5) * FAULT_CELL_M + (fault_hash(seed, salt, k) * 2.0 - 1.0) * FAULT_JITTER_M;
        let mut k = (u / FAULT_CELL_M).floor() as i64;
        if u >= fault(k) { k += 1; }
        // Block k lies between fault k-1 and fault k.
        let (d_lo, d_hi) = (u - fault(k - 1), fault(k) - u);
        let (plane, d) = if d_lo <= d_hi { (k - 1, d_lo) } else { (k, d_hi) };
        let d = d.max(0.0);
        if d >= RECESS_HALF_MAX_M || best.is_some_and(|(b, _)| b <= d) { continue; }
        best = Some((d, 0.4 + 0.6 * fault_hash(seed, salt ^ 0x7E7E, plane)));
    }
    best
}

/// Recess (zero or negative, metres) of a crush zone: smooth falloff over a
/// half width set by the slope, weighted by belt and openness. No flow routing.
fn fault_recess(col: &Column, footprint: f64, slope: f64, open: f64) -> f64 {
    let Some((d, depth)) = col.fault_gap else { return 0.0 };
    if bench_skipped(footprint, open) { return 0.0; }
    let half = FAULT_CRUSH_HALF_M + (RECESS_HALF_MAX_M - FAULT_CRUSH_HALF_M) * smooth(0.2, 0.6, slope);
    if d >= half { return 0.0; }
    let w = open.clamp(0.0, 1.0) * col.belt.clamp(0.0, 1.0);
    if w <= 0.0 { return 0.0; }
    let t = 1.0 - d / half;
    let recess = -RECESS_DEPTH_M * depth * t * t * (3.0 - 2.0 * t) * w;
    RECESS_COUNT.with(|c| if let Some(n) = c.get() { c.set(Some(n.saturating_add(1))); });
    recess
}

/// `bench_snapped` on a solved column: the nine contact samples reuse its fold.
/// The fault recess adds nothing unless `--tilted-fault-recess` is on.
pub(super) fn bench_snapped_at(seed: u32, col: &Column, top: f64, footprint: f64, slope: f64, open: f64,
    snap: Option<u32>) -> f64 {
    let base = bench_snapped_core(seed, col, top, footprint, slope, open, snap);
    let base = base + contact_knickpoint(seed, col, top + base, footprint, slope, open, snap);
    let base = if col.facet > 0.0 { base + flatiron_incision(col, top + base, footprint, slope, open) } else { base };
    if col.fault_gap.is_none() { return base; }
    base + fault_recess(col, footprint, slope, open)
}

/// Least drainage slope (tan) and largest footprint that take a knickpoint.
const KNICK_SLOPE_MIN: f64 = 0.12;
const KNICK_FOOTPRINT_MAX_M: f64 = 64.0;
/// Riser height range at a hard-over-soft contact, metres.
const KNICK_RISER_MIN_M: f64 = 1.0;
const KNICK_RISER_SPAN_M: f64 = 2.0;
/// Least resistance step between the beds that counts as hard over soft.
const KNICK_RESIST_GAP: f64 = 0.1;

/// Bed-contact knickpoint switch; off by default. Set once at startup
/// (`--tilted-contact-knickpoints`) before any chunk generates. Off leaves
/// terrain byte-identical; only gate 737 low-hill columns are affected.
static KNICKPOINTS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Step drainage slopes into risers at hard-over-soft bed contacts (startup only).
pub fn set_tilted_contact_knickpoints(on: bool) {
    KNICKPOINTS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn knickpoints_enabled() -> bool {
    KNICK_FORCE.with(|f| f.get()).unwrap_or_else(|| KNICKPOINTS_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the knickpoint switch on this thread (A/B probes).
    static KNICK_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// (low-hill drainage samples checked, samples stepped) while a probe counts.
    static KNICK_COUNT: std::cell::Cell<Option<(u32, u32)>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with knickpoints forced on or off on this thread only, then restore
/// the previous override. Callers must sample uncached columns.
pub(super) fn with_contact_knickpoints<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = KNICK_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    KNICK_FORCE.with(|c| c.set(prev));
    out
}

/// Start counting knickpoint checks on this thread (read-only probes).
pub(super) fn knick_count_begin() {
    KNICK_COUNT.with(|c| c.set(Some((0, 0))));
}

/// Stop counting and return (drainage samples checked, samples stepped).
pub(super) fn knick_count_end() -> (u32, u32) {
    KNICK_COUNT.with(|c| c.take()).unwrap_or((0, 0))
}

/// Gate 737 low hills: where a drainage slope runs just below a contact with a
/// harder bed on top of a softer one, the soft bed is cut back to a seeded
/// 1-3 m riser under the contact, so the slope steps instead of ramping.
/// Zero or negative (metres); never raises ground. `tread` is the bench top.
#[allow(clippy::too_many_arguments)]
fn contact_knickpoint(seed: u32, col: &Column, tread: f64, footprint: f64, slope: f64, open: f64,
    snap: Option<u32>) -> f64 {
    if snap.is_none() || col.exposure_floor <= 0.0 || !col.shown || !knickpoints_enabled() { return 0.0; }
    if slope < KNICK_SLOPE_MIN || footprint > KNICK_FOOTPRINT_MAX_M || bench_skipped(footprint, open) { return 0.0; }
    let count = |stepped: bool| KNICK_COUNT.with(|c| {
        if let Some((n, s)) = c.get() { c.set(Some((n.saturating_add(1), s.saturating_add(u32::from(stepped))))); }
    });
    let max = KNICK_RISER_MIN_M + KNICK_RISER_SPAN_M;
    // First hard-over-soft contact above the tread within the tallest riser.
    let mut contact = None;
    for i in 1..=12 {
        let y = tread + f64::from(i) * 0.25;
        let (lower, upper) = (strata::bed(bed_coord(col, y - 0.25)).resist, strata::bed(bed_coord(col, y + 0.25)).resist);
        if upper > lower + KNICK_RESIST_GAP { contact = Some(y); break; }
        if f64::from(i) * 0.25 >= max { break; }
    }
    let Some(y) = contact else { count(false); return 0.0 };
    // One riser height per contact, so it stays level along the bed.
    let key = (strata::bed(bed_coord(col, y + 0.25)).resist * 1.0e6).round() as i64;
    let riser = KNICK_RISER_MIN_M + KNICK_RISER_SPAN_M * fault_hash(seed, 15, key);
    let below = y - tread;
    if below >= riser { count(false); return 0.0; }
    count(true);
    // Drop the tread to `riser` under the contact (weighted by openness).
    -(riser - below) * open.clamp(0.0, 1.0)
}

fn bench_snapped_core(seed: u32, col: &Column, top: f64, footprint: f64, slope: f64, open: f64,
    snap: Option<u32>) -> f64 {
    let lift = bench_at(col, top, footprint, slope, open);
    let Some(generator) = snap else { return lift };
    // The gate-740 interbed tread is applied last in `ground_shaped_height`.
    let ledge = 0.0;
    let lift = lift + resistant_rib(generator, col, top, footprint, slope, open)
        + soft_recess(generator, col, top, footprint, slope, open);
    let recess = soft_undercut(generator, col, top, footprint, slope, open);
    if recess != 0.0 { return bench_contact_snap(seed, generator, col, top, lift) + recess + ledge; }
    bench_contact_snap(seed, generator, col, top, lift) + ledge
}

/// Bench lift moved to the nearest rock contact within 2 m of the tread.
fn bench_contact_snap(seed: u32, generator: u32, col: &Column, top: f64, lift: f64) -> f64 {
    if lift == 0.0 { return lift; }
    let tread = top + lift;
    // Nine samples at 0.5 m steps over -2..=2 m around the tread.
    let sample = |i: i32| rock_at(seed, generator, col, tread + f64::from(i) * 0.5);
    let prefer_cap = cap_snap_enabled();
    let counting = CAP_COUNT.with(|c| c.get().is_some());
    // Lower-bed resistance above upper-bed resistance across a contact.
    let resistant_cap = |offset: f64| {
        let y = tread + offset;
        strata::bed(bed_coord(col, y - 0.25)).resist > strata::bed(bed_coord(col, y + 0.25)).resist
    };
    let mut best: Option<f64> = None;
    let mut best_cap: Option<f64> = None;
    let mut below = sample(-4);
    for i in -3..=4 {
        let above = sample(i);
        if below.is_some() && above.is_some() && below != above {
            // Contact lies between the two samples.
            let offset = (f64::from(i) - 0.5) * 0.5;
            if best.is_none_or(|b| offset.abs() < b.abs()) { best = Some(offset); }
            if prefer_cap && best_cap.is_none_or(|b| offset.abs() < b.abs()) && resistant_cap(offset) {
                best_cap = Some(offset);
            }
        }
        below = above;
    }
    let chosen = best_cap.or(best);
    if counting {
        if let Some(offset) = chosen {
            let cap = best_cap.is_some() || resistant_cap(offset);
            CAP_COUNT.with(|c| {
                if let Some((snaps, caps)) = c.get() { c.set(Some((snaps + 1, caps + u32::from(cap)))); }
            });
        }
    }
    match chosen {
        Some(offset) => lift + offset,
        None => lift,
    }
}

/// Resistant-cap contact preference switch; off by default. Set once at
/// startup (`--tilted-cap-snap` or `VOXEL_TILTED_CAP_SNAP=1`) before any chunk
/// generates. No generator gate: off leaves terrain byte-identical.
static CAP_SNAP_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Prefer bench contacts with a harder bed under the tread (startup only).
pub fn set_tilted_cap_snap(on: bool) {
    CAP_SNAP_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn cap_snap_enabled() -> bool {
    CAP_SNAP_FORCE.with(|f| f.get()).unwrap_or_else(|| CAP_SNAP_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the resistant-cap snap switch on this thread (A/B probes).
    static CAP_SNAP_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with the resistant-cap snap forced on or off on this thread only,
/// then restore the previous override. Callers must sample uncached columns.
pub(super) fn with_tilted_cap_snap<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = CAP_SNAP_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    CAP_SNAP_FORCE.with(|c| c.set(prev));
    out
}

thread_local! {
    /// (contact snaps, resistant-cap snaps) while a probe on this thread counts.
    static CAP_COUNT: std::cell::Cell<Option<(u32, u32)>> = const { std::cell::Cell::new(None) };
}

/// Start counting contact snaps on this thread (read-only probes).
pub(super) fn cap_count_begin() {
    CAP_COUNT.with(|c| c.set(Some((0, 0))));
}

/// Stop counting and return (contact snaps, resistant-cap snaps).
pub(super) fn cap_count_end() -> (u32, u32) {
    CAP_COUNT.with(|c| c.take()).unwrap_or((0, 0))
}

thread_local! {
    /// Probe-only override of gate 740's bench facing; `None` keeps it on.
    static FACING_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

fn facing_enabled() -> bool {
    FACING_FORCE.with(|f| f.get()).unwrap_or(true)
}

/// Run `f` with the bench facing forced on or off on this thread only
/// (terrain probe A/B; generation never calls it).
pub(super) fn with_bench_facing<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = FACING_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    FACING_FORCE.with(|c| c.set(prev));
    out
}

/// Largest footprint whose benches read the hillside facing, metres.
const FACING_FOOTPRINT_MAX_M: f64 = 64.0;

/// Riser scale for `facing`, the downslope unit vector dotted with the dip
/// direction: scarps that cut the beds (below -0.3) stand 1.6x, dip slopes
/// that follow them (above +0.3) 0.4x, linear between.
fn facing_scale(facing: f64) -> f64 {
    1.0 - (facing.clamp(-0.3, 0.3) / 0.3) * 0.6
}

/// Gate 740: `bench_snapped_at` with the riser scaled by which way the
/// hillside faces the dip, on footprints up to 64 m. Dip slopes keep the
/// contact snap, so their short tread lies on a bed plane. `downslope` is a
/// body-space vector (zero when unknown, which leaves the bench unchanged).
/// Older generators and coarser footprints return `bench_snapped_at` exactly.
#[allow(clippy::too_many_arguments)]
pub(super) fn bench_faced_at(seed: u32, col: &Column, top: f64, footprint: f64, slope: f64, open: f64,
    snap: Option<u32>, downslope: DVec3) -> f64 {
    let d = downslope.normalize_or(DVec3::ZERO);
    let generator = match snap {
        Some(g) if engine_voxel::uses_thin_interbeds(g) && footprint <= FACING_FOOTPRINT_MAX_M
            && d != DVec3::ZERO && col.dip_dir != DVec3::ZERO && facing_enabled() => g,
        _ => return bench_snapped_at(seed, col, top, footprint, slope, open, snap),
    };
    let scale = facing_scale(d.dot(col.dip_dir));
    let lift = bench_at(col, top, footprint, slope, open) * scale;
    // The gate-740 interbed tread is applied last in `ground_shaped_height`.
    let ledge = 0.0;
    let recess = soft_undercut(generator, col, top, footprint, slope, open);
    let lift = lift + resistant_rib(generator, col, top, footprint, slope, open)
        + soft_recess(generator, col, top, footprint, slope, open);
    bench_contact_snap(seed, generator, col, top, lift) + recess + ledge
}

/// Scarp/dip asymmetry switch; off by default. Set once at startup
/// (`--tilted-scarp-asymmetry`) before any chunk generates. No generator gate:
/// off leaves terrain byte-identical.
static SCARP_ASYM_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Scale tilted bench risers by hillside facing on every tilted gate (startup only).
pub fn set_tilted_scarp_asymmetry(on: bool) {
    SCARP_ASYM_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn scarp_asymmetry_enabled() -> bool {
    SCARP_ASYM_FORCE.with(|f| f.get()).unwrap_or_else(|| SCARP_ASYM_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the scarp asymmetry switch on this thread (A/B probes).
    static SCARP_ASYM_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// (scarp-facing, dip-facing) bench samples scaled while a probe counts.
    static SCARP_ASYM_COUNT: std::cell::Cell<Option<(u32, u32)>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with the scarp asymmetry forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_scarp_asymmetry<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = SCARP_ASYM_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    SCARP_ASYM_FORCE.with(|c| c.set(prev));
    out
}

/// Start counting scarp/dip scaled bench samples on this thread (read-only probes).
pub(super) fn scarp_asym_count_begin() {
    SCARP_ASYM_COUNT.with(|c| c.set(Some((0, 0))));
}

/// Stop counting and return (scarp-facing, dip-facing) scaled bench samples.
pub(super) fn scarp_asym_count_end() -> (u32, u32) {
    SCARP_ASYM_COUNT.with(|c| c.take()).unwrap_or((0, 0))
}

/// Bench lift scale for the opt-in scarp asymmetry: `downslope` (body space)
/// dotted with the down-dip direction, 0.45 on dip-aligned slabs up to 1.35 on
/// opposed scarps, linear across +-0.3. Returns 1.0 when off, off-belt, with
/// no known downslope, or where gate 740's near-field facing already applies.
pub(super) fn scarp_asymmetry_scale(seed: u32, col: &Column, p: DVec3, footprint: f64, snap: Option<u32>,
    downslope: DVec3) -> f64 {
    if !scarp_asymmetry_enabled() || !col.shown || col.belt <= 0.0 { return 1.0; }
    if snap.is_some_and(engine_voxel::uses_thin_interbeds) && footprint <= FACING_FOOTPRINT_MAX_M { return 1.0; }
    let d = downslope.normalize_or(DVec3::ZERO);
    if d == DVec3::ZERO { return 1.0; }
    let dip = if col.dip_dir != DVec3::ZERO { col.dip_dir } else { dip_direction(seed, p) };
    if dip == DVec3::ZERO { return 1.0; }
    let facing = d.dot(dip);
    SCARP_ASYM_COUNT.with(|c| if let Some((s, k)) = c.get() {
        if facing < -0.3 { c.set(Some((s.saturating_add(1), k))); }
        else if facing > 0.3 { c.set(Some((s, k.saturating_add(1)))); }
    });
    0.9 - 0.45 * (facing.clamp(-0.3, 0.3) / 0.3)
}

/// Tallest outcrop rib on a resistant bed, metres at full weight.
const RIB_LIFT_MAX_M: f64 = 0.75;
/// Ribs fade linearly to zero at this footprint, metres.
const RIB_FOOTPRINT_MAX_M: f64 = 4.0;
/// Smallest slope tan and bed resistance that carry a rib.
const RIB_SLOPE_MIN: f64 = 0.18;
const RIB_RESIST_MIN: f64 = 0.65;

/// Outcrop-rib switch; off by default. Set once at startup from the
/// `--tilted-outcrop-ribs` CLI flag, before any chunk generates. Off leaves
/// terrain byte-identical.
static OUTCROP_RIBS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Turn the gate-740 resistant outcrop ribs on or off (startup only).
pub fn set_tilted_outcrop_ribs(on: bool) {
    OUTCROP_RIBS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn outcrop_ribs_enabled() -> bool {
    RIB_FORCE.with(|f| f.get()).unwrap_or_else(|| OUTCROP_RIBS_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the rib switch on this thread (A/B probes).
    static RIB_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with outcrop ribs forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_outcrop_ribs<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = RIB_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    RIB_FORCE.with(|c| c.set(prev));
    out
}

thread_local! {
    /// Bench samples that took an outcrop rib while a probe counts.
    static RIB_COUNT: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// Start counting outcrop-rib bench samples on this thread (read-only probes).
pub(super) fn rib_count_begin() {
    RIB_COUNT.with(|c| c.set(Some(0)));
}

/// Stop counting and return the outcrop-rib bench samples.
pub(super) fn rib_count_end() -> u32 {
    RIB_COUNT.with(|c| c.take()).unwrap_or(0)
}

/// Gate 740, opt in: on a fine hillside (footprint up to 4 m, slope tan at
/// least 0.18) whose surface lies in a resistant bed, lift the ground up to
/// 0.75 m, faded to zero at a 4 m footprint and weighted by belt and openness,
/// so hard beds stand out of the slope as ribs. Reuses the solved column;
/// returns 0.0 (no change) when off or not applicable.
fn resistant_rib(generator: u32, col: &Column, top: f64, footprint: f64, slope: f64, open: f64) -> f64 {
    if !engine_voxel::uses_thin_interbeds(generator) || !col.shown || !outcrop_ribs_enabled() { return 0.0; }
    if bench_skipped(footprint, open) || footprint > RIB_FOOTPRINT_MAX_M || slope < RIB_SLOPE_MIN { return 0.0; }
    let w = open.clamp(0.0, 1.0) * col.belt.clamp(0.0, 1.0);
    if w <= 0.0 { return 0.0; }
    if strata::bed(bed_coord(col, top)).resist < RIB_RESIST_MIN { return 0.0; }
    let fade = (1.0 - footprint.max(0.0) / RIB_FOOTPRINT_MAX_M).clamp(0.0, 1.0);
    let rib = RIB_LIFT_MAX_M * fade * w;
    if rib > 0.0 {
        RIB_COUNT.with(|c| if let Some(n) = c.get() { c.set(Some(n.saturating_add(1))); });
    }
    rib
}

/// Deepest soft-bed recess on a weak bed, metres at full weight.
const SOFT_RECESS_MAX_M: f64 = 0.5;
/// Largest bed resistance that is cut back into a recess.
const SOFT_RECESS_RESIST_MAX: f64 = 0.35;
/// The recess tapers to zero within this structural distance of a bed contact, metres.
const SOFT_RECESS_TAPER_M: f64 = 2.0;

/// Soft-bed recess switch; off by default. Set once at startup from the
/// `--tilted-soft-recess` CLI flag, before any chunk generates. Off leaves
/// terrain byte-identical.
static SOFT_RECESS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Turn the gate-740 soft-bed recesses on or off (startup only).
pub fn set_tilted_soft_recess(on: bool) {
    SOFT_RECESS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Startup state of the soft-bed recess switch (ignores probe overrides), for
/// logs and the engine probe.
pub fn tilted_soft_recess_on() -> bool {
    SOFT_RECESS_ON.load(std::sync::atomic::Ordering::Relaxed)
}

fn soft_recess_enabled() -> bool {
    SOFT_RECESS_FORCE.with(|f| f.get()).unwrap_or_else(|| SOFT_RECESS_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the soft-recess switch on this thread (A/B probes).
    static SOFT_RECESS_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// Bench samples that took a soft-bed recess while a probe counts.
    static SOFT_RECESS_COUNT: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with soft-bed recesses forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_soft_recess<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = SOFT_RECESS_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    SOFT_RECESS_FORCE.with(|c| c.set(prev));
    out
}

/// Start counting soft-bed recess bench samples on this thread (read-only probes).
pub(super) fn soft_recess_count_begin() {
    SOFT_RECESS_COUNT.with(|c| c.set(Some(0)));
}

/// Stop counting and return the soft-bed recess bench samples.
pub(super) fn soft_recess_count_end() -> u32 {
    SOFT_RECESS_COUNT.with(|c| c.take()).unwrap_or(0)
}

/// Gate 740, opt in: the mirror of `resistant_rib`. On a fine hillside
/// (footprint up to 4 m, slope tan at least 0.18) whose surface lies in a weak
/// bed (resistance at most 0.35), lower the ground up to 0.5 m, faded to zero
/// at a 4 m footprint, weighted by belt and openness and tapered to zero at
/// the bed's contacts, so weak beds sit back along their outcrop trace.
/// Returns 0.0 or a negative lift (no change when off or not applicable).
fn soft_recess(generator: u32, col: &Column, top: f64, footprint: f64, slope: f64, open: f64) -> f64 {
    if !engine_voxel::uses_thin_interbeds(generator) || !col.shown || !soft_recess_enabled() { return 0.0; }
    if bench_skipped(footprint, open) || footprint > RIB_FOOTPRINT_MAX_M || slope < RIB_SLOPE_MIN { return 0.0; }
    let w = open.clamp(0.0, 1.0) * col.belt.clamp(0.0, 1.0);
    if w <= 0.0 { return 0.0; }
    let s = bed_coord(col, top);
    if strata::bed(s).resist > SOFT_RECESS_RESIST_MAX { return 0.0; }
    // Structural distance to the nearer contact, scanned in 0.25 m steps.
    let mut edge = SOFT_RECESS_TAPER_M;
    for i in 1..=8 {
        let d = f64::from(i) * 0.25;
        if !same_formation(s, s + d) || !same_formation(s, s - d) {
            let (mut inside, mut outside) = (d - 0.25, d);
            for _ in 0..8 {
                let mid = 0.5 * (inside + outside);
                if same_formation(s, s + mid) && same_formation(s, s - mid) { inside = mid; } else { outside = mid; }
            }
            edge = inside;
            break;
        }
    }
    let taper = (edge / SOFT_RECESS_TAPER_M).clamp(0.0, 1.0);
    let fade = (1.0 - footprint.max(0.0) / RIB_FOOTPRINT_MAX_M).clamp(0.0, 1.0);
    let recess = SOFT_RECESS_MAX_M * fade * w * taper;
    if recess > 0.0 {
        SOFT_RECESS_COUNT.with(|c| if let Some(n) = c.get() { c.set(Some(n.saturating_add(1))); });
    }
    -recess
}

/// Scarp notch depth range at full weight, metres (0.6-1.4 per bed).
const SCARP_NOTCH_MIN_M: f64 = 0.6;
const SCARP_NOTCH_SPAN_M: f64 = 0.8;
/// Structural bed spacing of the notches, metres (6-12, seeded per world).
const SCARP_NOTCH_SPACING_MIN_M: f64 = 6.0;
const SCARP_NOTCH_SPACING_SPAN_M: f64 = 6.0;
/// Share of each bed, at its base, that is the softer recessed interbed.
const SCARP_NOTCH_SHARE: f64 = 0.3;
/// Notches apply on footprints up to this size and slopes at least this tan.
const SCARP_NOTCH_FOOTPRINT_MAX_M: f64 = 16.0;
const SCARP_NOTCH_SLOPE_MIN: f64 = 0.25;

/// Scarp-notch switch; off by default. Set once at startup from the
/// `--tilted-scarp-notches` CLI flag, before any chunk generates. No new gate:
/// off leaves terrain byte-identical.
static SCARP_NOTCHES_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Cut softer interbed notches into gate-737 tilted scarps (startup only).
pub fn set_tilted_scarp_notches(on: bool) {
    SCARP_NOTCHES_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn scarp_notches_enabled() -> bool {
    SCARP_NOTCHES_FORCE.with(|f| f.get()).unwrap_or_else(|| SCARP_NOTCHES_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the scarp-notch switch on this thread (A/B probes).
    static SCARP_NOTCHES_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// Samples that took a scarp notch while a probe counts.
    static SCARP_NOTCH_COUNT: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with scarp notches forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(super) fn with_scarp_notches<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = SCARP_NOTCHES_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    SCARP_NOTCHES_FORCE.with(|c| c.set(prev));
    out
}

/// Start counting scarp-notch samples on this thread (read-only probes).
pub(super) fn scarp_notch_count_begin() {
    SCARP_NOTCH_COUNT.with(|c| c.set(Some(0)));
}

/// Stop counting and return the scarp-notch samples.
pub(super) fn scarp_notch_count_end() -> u32 {
    SCARP_NOTCH_COUNT.with(|c| c.take()).unwrap_or(0)
}

/// Bed-contrast notch weighting applies on footprints up to this size; the
/// depth scale is the cap/interbed resistance ratio clamped to this range.
const SCARP_CONTRAST_FOOTPRINT_MAX_M: f64 = 4.0;
const SCARP_CONTRAST_SCALE_MIN: f64 = 0.5;
const SCARP_CONTRAST_SCALE_MAX: f64 = 1.6;

/// Bed-contrast notch switch; off by default. Set once at startup from the
/// `--scarp-contrast-notches` CLI flag. Only reached when scarp notches are
/// on; off leaves terrain byte-identical.
static SCARP_CONTRAST_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Weight scarp notch depth by buried-bed resistance contrast (startup only).
pub fn set_scarp_contrast_notches(on: bool) {
    SCARP_CONTRAST_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn scarp_contrast_enabled() -> bool {
    SCARP_CONTRAST_FORCE.with(|f| f.get()).unwrap_or_else(|| SCARP_CONTRAST_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the bed-contrast notch switch on this thread.
    static SCARP_CONTRAST_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

thread_local! {
    /// Probe-only tally of contrast-weighted notches: [deepened, shallowed,
    /// unchanged, no contrast sample]. `None` when not counting.
    static SCARP_CONTRAST_COUNT: std::cell::Cell<Option<[u32; 4]>> = const { std::cell::Cell::new(None) };
}

fn scarp_contrast_tally(slot: usize) {
    SCARP_CONTRAST_COUNT.with(|c| if let Some(mut v) = c.get()
        && let Some(n) = v.get_mut(slot)
    {
        *n = n.saturating_add(1);
        c.set(Some(v));
    });
}

/// Start tallying contrast-weighted notches on this thread (read-only probes).
pub(super) fn scarp_contrast_count_begin() {
    SCARP_CONTRAST_COUNT.with(|c| c.set(Some([0; 4])));
}

/// Stop tallying and return [deepened, shallowed, unchanged, unsampled].
pub(super) fn scarp_contrast_count_end() -> [u32; 4] {
    SCARP_CONTRAST_COUNT.with(|c| c.take()).unwrap_or([0; 4])
}

/// Run `f` with bed-contrast notch weighting forced on or off on this thread
/// only, then restore the previous override. Callers must sample uncached columns.
pub(super) fn with_scarp_contrast<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = SCARP_CONTRAST_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    SCARP_CONTRAST_FORCE.with(|c| c.set(prev));
    out
}

/// Gate 737, opt in: on a steep fine hillside whose downslope opposes the dip
/// (a scarp cutting across the beds), lower the ground by a seeded 0.6-1.4 m
/// in the base 30% of each structural bed, beds 6-12 m apart, tent-shaped so
/// the notch closes at both ends. Weighted by belt, `keep` and how squarely the
/// slope faces against the dip. Returns 0.0 or a negative lift, bounded to
/// 1.4 m; 0.0 when off, below gate 737 or with no known downslope.
/// With `--scarp-contrast-notches` at footprints up to 4 m, `contrast(span)`
/// (cap over interbed resistance across a contact `span` metres away, read
/// lazily) scales the depth by 0.5-1.6, so the bound becomes 2.24 m.
#[allow(clippy::too_many_arguments)]
pub(super) fn scarp_notch(seed: u32, generator: u32, col: &Column, top: f64, footprint: f64, slope: f64,
    keep: f64, downslope: DVec3, contrast: impl FnOnce(f64) -> Option<f64>) -> f64 {
    if !engine_voxel::uses_buried_history(generator) || !col.shown || !scarp_notches_enabled() { return 0.0; }
    if footprint > SCARP_NOTCH_FOOTPRINT_MAX_M || slope < SCARP_NOTCH_SLOPE_MIN || col.dip_dir == DVec3::ZERO { return 0.0; }
    let d = downslope.normalize_or(DVec3::ZERO);
    if d == DVec3::ZERO { return 0.0; }
    // Facing weight: 0 at dot -0.3, full against the dip at -0.6 or less.
    let face = ((-d.dot(col.dip_dir) - 0.3) / 0.3).clamp(0.0, 1.0);
    let w = face * keep.clamp(0.0, 1.0) * col.belt.clamp(0.0, 1.0);
    if w <= 0.0 { return 0.0; }
    let s = bed_coord(col, top);
    if !s.is_finite() { return 0.0; }
    let spacing = SCARP_NOTCH_SPACING_MIN_M + SCARP_NOTCH_SPACING_SPAN_M * fault_hash(seed, 140, 0);
    let bed = (s / spacing).floor();
    let t = (s - bed * spacing) / spacing / SCARP_NOTCH_SHARE;
    if !(0.0..1.0).contains(&t) { return 0.0; }
    let tent = 1.0 - (2.0 * t - 1.0).abs();
    let depth = SCARP_NOTCH_MIN_M + SCARP_NOTCH_SPAN_M * fault_hash(seed, 141, bed as i64);
    let fade = (1.0 - footprint.max(0.0) / SCARP_NOTCH_FOOTPRINT_MAX_M).clamp(0.0, 1.0);
    let mut notch = (depth * tent * w * fade).clamp(0.0, SCARP_NOTCH_MIN_M + SCARP_NOTCH_SPAN_M);
    if notch > 0.0 && footprint <= SCARP_CONTRAST_FOOTPRINT_MAX_M && scarp_contrast_enabled() {
        match contrast(spacing * 0.5).filter(|r| r.is_finite()) {
            Some(ratio) => {
                let k = ratio.clamp(SCARP_CONTRAST_SCALE_MIN, SCARP_CONTRAST_SCALE_MAX);
                notch *= k;
                scarp_contrast_tally(if k > 1.0 { 0 } else if k < 1.0 { 1 } else { 2 });
            }
            None => scarp_contrast_tally(3),
        }
    }
    if notch > 0.0 {
        SCARP_NOTCH_COUNT.with(|c| if let Some(n) = c.get() { c.set(Some(n.saturating_add(1))); });
    }
    -notch
}

/// The tilted column at a point, for callers that query several elevations.
pub(super) fn rock_column(seed: u32, generator: u32, p: DVec3, collision: f64, relief: f64) -> Column {
    column_gated(seed, p, collision, relief, low_ramp(generator), engine_voxel::uses_thin_interbeds(generator))
}

/// Rock of the tilted package at an elevation on a solved column, or `None`
/// outside the belt.
pub(super) fn rock_at(seed: u32, generator: u32, col: &Column, elevation: f64) -> Option<BlockId> {
    if !col.shown { return None; }
    let s = interbed_s(col, elevation);
    if engine_voxel::uses_thin_interbeds(generator)
        && let Some(rock) = interbed_rock(seed, s)
    {
        return Some(rock);
    }
    Some(strata::rock(s, 0.0))
}

/// Structural height the rock fill reads at `y` on a solved column.
fn interbed_s(col: &Column, y: f64) -> f64 {
    // Fault throw is zero below gate 740, so this is `y + fold` there.
    let s = bed_coord(col, y);
    // Bed-thickness cycling: the rock bands follow the same 12-bed package as
    // the benches on gate 737 low hills; off leaves `s` untouched.
    if col.exposure_floor > 0.0 && bed_cycle_enabled() { bed_cycle_warp(s) } else { s }
}

/// Same formation at two structural heights: `resist` is a function of the
/// formation index only, so equal values mean one formation.
fn same_formation(a: f64, b: f64) -> bool {
    (strata::bed(a).resist - strata::bed(b).resist).abs() < 1e-9
}

/// Marker-bed switch; off by default. Set once at startup from the
/// `--tilted-marker-beds` CLI flag, before any chunk generates. Off leaves
/// terrain byte-identical.
static MARKER_BEDS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Turn the gate-740 thin marker beds on or off (startup only).
pub fn set_tilted_marker_beds(on: bool) {
    MARKER_BEDS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn marker_beds_enabled() -> bool {
    MARKER_BEDS_ON.load(std::sync::atomic::Ordering::Relaxed)
}

thread_local! {
    /// Rock lookups that landed in a marker bed while a probe counts.
    static MARKER_COUNT: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// Start counting marker-bed rock lookups on this thread (read-only probes).
pub(super) fn marker_count_begin() {
    MARKER_COUNT.with(|c| c.set(Some(0)));
}

/// Stop counting and return the marker-bed rock lookups.
pub(super) fn marker_count_end() -> u32 {
    MARKER_COUNT.with(|c| c.take()).unwrap_or(0)
}

/// Formations thinner than this get no marker beds, metres.
const MARKER_FORMATION_MIN_M: f64 = 4.0;
/// Marker-bed thickness range, metres.
const MARKER_THICK_MIN_M: f64 = 0.5;
const MARKER_THICK_SPAN_M: f64 = 1.0;

/// Contact of the formation holding `s` in direction `dir`: 0.5 m steps (a
/// formation is at most about 32 m thick), then bisection so the contact does
/// not depend on where inside the formation the walk started.
fn formation_contact(s: f64, dir: f64) -> Option<f64> {
    let mut x = s;
    for _ in 0..80 {
        let next = x + dir * 0.5;
        if !same_formation(s, next) {
            let (mut inside, mut outside) = (x, next);
            for _ in 0..12 {
                let mid = 0.5 * (inside + outside);
                if same_formation(s, mid) { inside = mid; } else { outside = mid; }
            }
            return Some(inside);
        }
        x = next;
    }
    None
}

/// Gate 740, opt in: a thick formation holds 1 to 3 seeded marker beds 0.5 to
/// 1.5 m thick, each taking the rock of the formation above or below it (the
/// rocks a thin interbed already uses) when that rock differs from its own.
fn marker_rock(seed: u32, s: f64) -> Option<BlockId> {
    let (lo, hi) = (formation_contact(s, -1.0)?, formation_contact(s, 1.0)?);
    let thick = hi - lo;
    if thick < MARKER_FORMATION_MIN_M { return None; }
    // `resist` is a function of the formation index only: a stable key.
    let key = (strata::bed(s).resist * 1.0e6).round() as i64;
    let count = 1 + (fault_hash(seed, 16, key) * 3.0).floor().clamp(0.0, 2.0) as i64;
    let own = strata::rock(s, 0.0);
    for k in 0..count {
        let cell = key.wrapping_mul(4).wrapping_add(k);
        let half = 0.5 * (MARKER_THICK_MIN_M + MARKER_THICK_SPAN_M * fault_hash(seed, 17, cell));
        let mid = lo + half + (thick - 2.0 * half) * (0.15 + 0.7 * fault_hash(seed, 18, cell));
        if (s - mid).abs() > half { continue; }
        let up = fault_hash(seed, 19, cell) < 0.5;
        let pick = |above: bool| strata::rock(if above { hi + 0.75 } else { lo - 0.75 }, 0.0);
        let rock = [pick(up), pick(!up)].into_iter().find(|r| *r != own)?;
        MARKER_COUNT.with(|c| if let Some(n) = c.get() { c.set(Some(n.saturating_add(1))); });
        return Some(rock);
    }
    None
}

/// Gate 740: the thin interbed at `s`, else (with `--tilted-marker-beds`) a
/// seeded marker bed; `None` keeps the formation's own rock.
fn interbed_rock(seed: u32, s: f64) -> Option<BlockId> {
    let thin = thin_interbed_rock(seed, s);
    if thin.is_some() || !marker_beds_enabled() { return thin; }
    marker_rock(seed, s)
}

/// Gate 740: rock of a thin interbed at structural height `s`, read through
/// the shared `super::strata::interbed` lookup on the dipping height so it
/// follows the beds. The formation's contacts are found by 0.5 m steps (it is
/// at most about 32 m thick); the interbed takes the adjacent formation's rock.
fn thin_interbed_rock(seed: u32, s: f64) -> Option<BlockId> {
    let (base, top, above) = super::strata::interbed(seed, s)?;
    let (lo, hi) = (formation_contact(s, -1.0)?, formation_contact(s, 1.0)?);
    if !super::strata::interbed_fits(base, top, lo, hi) { return None; }
    Some(strata::rock(if above { hi + 0.75 } else { lo - 0.75 }, 0.0))
}

/// Tallest riser an interbed ledge cuts, in metres.
const LEDGE_RISER_MAX_M: f64 = 1.5;
/// Largest footprint and smallest slope tan that get interbed ledges.
const LEDGE_FOOTPRINT_MAX_M: f64 = 2.0;
const LEDGE_SLOPE_MIN: f64 = 0.35;
/// Height step of the tread scan, in metres (12 steps reach the riser cap).
const LEDGE_SCAN_M: f64 = 0.125;

thread_local! {
    /// Columns the interbed tread reached and snapped while a probe counts.
    static LEDGE_COUNT: std::cell::Cell<Option<(u32, u32)>> = const { std::cell::Cell::new(None) };
    /// Probe-only override: `Some(false)` drops the interbed ledge on this
    /// thread (A/B probes). `None` (default) keeps it wherever gate 740 applies.
    static INTERBED_LEDGE_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with the gate-740 interbed ledge forced on or off on this thread
/// only, then restore the previous state. Generation never calls this.
pub(super) fn with_interbed_ledges<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = INTERBED_LEDGE_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    INTERBED_LEDGE_FORCE.with(|c| c.set(prev));
    out
}

/// Start counting interbed-tread columns on this thread (read-only probes).
pub(super) fn ledge_count_begin() {
    LEDGE_COUNT.with(|c| c.set(Some((0, 0))));
}

/// Stop counting and return (columns the tread reached, columns it snapped).
pub(super) fn ledge_count_end() -> (u32, u32) {
    LEDGE_COUNT.with(|c| c.take()).unwrap_or((0, 0))
}

/// Gate 740 interbed tread, in metres, applied last to fine tilted ground:
/// ground inside a thin or marker interbed lifts to the bed's top contact
/// (riser capped at 1.5 m) and ground just above one drops onto that contact,
/// so the resistant bed holds a flat tread. Reads the rock fill's own lookup
/// on the shared column; a pure function of seed, column and height.
pub(super) fn interbed_tread(seed: u32, generator: u32, col: &Column, ground: f64, footprint: f64, slope: f64) -> f64 {
    if !engine_voxel::uses_thin_interbeds(generator) || !col.shown { return 0.0; }
    if INTERBED_LEDGE_FORCE.with(|c| c.get()) == Some(false) { return 0.0; }
    if !(footprint <= LEDGE_FOOTPRINT_MAX_M && slope >= LEDGE_SLOPE_MIN) || !ground.is_finite() { return 0.0; }
    let inside = |y: f64| interbed_rock(seed, interbed_s(col, y)).is_some();
    let steps = (LEDGE_RISER_MAX_M / LEDGE_SCAN_M).round() as u32;
    let offset = if inside(ground) {
        (1..=steps).map(|j| f64::from(j) * LEDGE_SCAN_M).find(|&d| !inside(ground + d)).unwrap_or(LEDGE_RISER_MAX_M)
    } else {
        (1..=steps).find(|&i| inside(ground - f64::from(i) * LEDGE_SCAN_M))
            .map_or(0.0, |i| -f64::from(i - 1) * LEDGE_SCAN_M)
    };
    LEDGE_COUNT.with(|c| if let Some((r, s)) = c.get() {
        c.set(Some((r.saturating_add(1), s.saturating_add(u32::from(offset != 0.0)))));
    });
    offset
}

/// Deepest soft-bed undercut below a resistant contact, in metres at full weight.
const UNDERCUT_MAX_M: f64 = 1.0;
/// A bed softer than this, under one at least this much harder 1.5 m up, is undercut.
const UNDERCUT_SOFT_MAX: f64 = 0.35;
const UNDERCUT_CONTRAST_MIN: f64 = 0.25;

/// Soft-bed undercut switch; off by default. Set once at startup from the
/// `--tilted-undercut` CLI flag, before any chunk generates.
static UNDERCUT_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Turn the gate-740 soft-bed undercut on or off (startup only).
pub fn set_tilted_undercut(on: bool) {
    UNDERCUT_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn undercut_enabled() -> bool {
    UNDERCUT_FORCE.with(|f| f.get()).unwrap_or_else(|| UNDERCUT_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the undercut switch on this thread (A/B probes).
    static UNDERCUT_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with the soft-bed undercut forced on or off on this thread only,
/// then restore the previous override. Callers must sample uncached columns.
pub(super) fn with_undercut<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = UNDERCUT_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    UNDERCUT_FORCE.with(|c| c.set(prev));
    out
}

/// Gate 740, opt in: on a fine, steep column whose surface lies in a weak bed
/// just below a resistant contact, recess the ground (up to 1 m, faded to zero
/// at a 2 m footprint) so the harder bed overhangs. Reuses the solved column;
/// returns 0.0 (no change) when off or not applicable.
fn soft_undercut(generator: u32, col: &Column, top: f64, footprint: f64, slope: f64, open: f64) -> f64 {
    if !engine_voxel::uses_thin_interbeds(generator) || !col.shown || !undercut_enabled() { return 0.0; }
    if bench_skipped(footprint, open) || footprint > LEDGE_FOOTPRINT_MAX_M || slope < LEDGE_SLOPE_MIN { return 0.0; }
    let w = open.clamp(0.0, 1.0) * col.belt.clamp(0.0, 1.0);
    if w <= 0.0 { return 0.0; }
    let s = bed_coord(col, top);
    let here = strata::bed(s).resist;
    if here >= UNDERCUT_SOFT_MAX || strata::bed(s + 1.5).resist - here < UNDERCUT_CONTRAST_MIN { return 0.0; }
    let fade = (1.0 - footprint.max(0.0) / LEDGE_FOOTPRINT_MAX_M).clamp(0.0, 1.0);
    -UNDERCUT_MAX_M * w * fade
}
