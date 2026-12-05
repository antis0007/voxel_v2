//! Nested channel routing inside a shared spherical drainage edge.
use super::{Flow, Mesh, Migration, Reach, SEA, SOURCE_AREA, Section, on_sphere, smooth};
use crate::planet::noise_at;
use glam::DVec3;

/// Give all the reaches at a confluence one low point in the same transect.
pub(in crate::planetary) fn channel_anchors(
    mesh: &Mesh, height: &[f64], flow: &Flow, erodibility: &[f64], seed: u32,
) -> Vec<DVec3> {
    let mut anchors: Vec<_> = mesh.directions.iter().copied().map(on_sphere).collect();
    let mut incoming = vec![None; anchors.len()];
    for (i, &r) in flow.receiver.iter().enumerate() {
        if i != r && height[i] > SEA && incoming[r].is_none_or(|j| flow.discharge[i] > flow.discharge[j]) {
            incoming[r] = Some(i);
        }
    }
    for (i, &r) in flow.receiver.iter().enumerate() {
        if i == r || height[r] <= SEA || flow.discharge[i] < SOURCE_AREA
            || flow.spill[i] > height[i] + 0.75 || flow.spill[r] > height[r] + 0.75
        {
            continue;
        }
        let a = mesh.directions[i];
        let b = mesh.directions[r];
        let start = anchors[i];
        let length = start.distance(on_sphere(b));
        let grade = (height[i] - height[r]).max(0.0) / length;
        let width = Section::from_runoff(flow.discharge[i], grade).width;
        let mobility = mobility(width, grade);
        let upstream = incoming[i].map_or(a, |j| mesh.directions[j]);
        let normal = a.cross(b - upstream).normalize_or_zero();
        let range = (4.0 * width + 12.0).min(0.20 * length) * mobility;
        let mut best = (0.0, f64::INFINITY);
        for step in -4..=4 {
            let fraction = f64::from(step) * 0.25;
            let candidate = start + normal * (range * fraction);
            let rise = mesh.sample(height, candidate.normalize()) - height[i];
            if rise > 1.5 + 2.0 * mobility { continue; }
            let weak = material(mesh, erodibility, candidate, seed);
            let cost = rise * 0.65 + fraction * fraction * 0.65 - weak * 2.5;
            if cost < best.1 { best = (range * fraction, cost); }
        }
        anchors[i] = on_sphere(start + normal * best.0);
    }
    anchors
}

pub(super) fn material(mesh: &Mesh, erodibility: &[f64], p: DVec3, seed: u32) -> f64 {
    mesh.sample(erodibility, p.normalize())
        + 0.54 * noise_at(p / 87.0, seed.wrapping_add(1203))
        + 0.21 * noise_at(p / 26.0, seed.wrapping_add(1207))
}

static BED_INCISION_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Opt-in (`--channel-bed-incision`, default off): gate 737 channels on
/// sloped valley flanks cut an extra bedrock step. Set once at startup.
pub fn set_channel_bed_incision(on: bool) {
    BED_INCISION_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

static STRIKE_INCISION_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Opt-in (`--channel-strike-incision`, default off): the gate 737 bed
/// incision step deepens on strike-parallel reaches over weak interbeds (up
/// to 1.4x) and shallows on cross-strike reaches in resistant beds (down to
/// 0.65x). Needs `--channel-bed-incision`. Set once at startup.
pub fn set_channel_strike_incision(on: bool) {
    STRIKE_INCISION_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub(in crate::planetary) fn strike_incision_enabled() -> bool {
    STRIKE_INCISION_FORCE.with(|f| f.get())
        .unwrap_or_else(|| STRIKE_INCISION_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the strike incision switch on this thread (A/B probes).
    static STRIKE_INCISION_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with strike incision forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(in crate::planetary) fn with_strike_incision<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = STRIKE_INCISION_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    STRIKE_INCISION_FORCE.with(|c| c.set(prev));
    out
}

/// Depth factor for a channel reach: `align` 0 cross-strike .. 1 along
/// strike, `weakness` 0 hard .. 1 soft bed, `contrast` the resistance of the
/// neighbouring beds over the floor bed (>1 means a weak interbed between
/// harder ones). 1.4x at most along strike in weak interbeds, 0.65x at least
/// across strike in resistant beds.
pub(in crate::planetary) fn strike_incision_factor(align: f64, weakness: f64, contrast: f64) -> f64 {
    let a = if align.is_finite() { align.clamp(0.0, 1.0) } else { return 1.0 };
    let w = if weakness.is_finite() { weakness.clamp(0.0, 1.0) } else { 0.0 };
    let c = if contrast.is_finite() { smooth(1.0, 2.0, contrast) } else { 0.0 };
    let interbed = (w * (0.5 + 0.5 * c)).clamp(0.0, 1.0);
    let deepen = 1.0 + 0.4 * a * interbed;
    let shallow = 1.0 - 0.35 * (1.0 - a) * (1.0 - w);
    (deepen * shallow).clamp(0.65, 1.4)
}

static WATER_GAP_NOTCHES_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Opt-in (`--channel-water-gap-notches`, default off): gate 737 low-order
/// channels crossing tilted strike ridges on steep ground cut a stepped
/// bedrock notch, at most 4.5 m deep and 14 m either side of the channel.
/// Set once at startup.
pub fn set_channel_water_gap_notches(on: bool) {
    WATER_GAP_NOTCHES_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

thread_local! {
    /// Probe-only override of the water-gap notch switch on this thread (A/B probes).
    static WATER_GAP_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// Probe-only tally of notched columns, their summed cut in metres and
    /// how many of them were left showing bare bedrock.
    static WATER_GAP_COUNT: std::cell::Cell<Option<(u32, f64, u32)>> = const { std::cell::Cell::new(None) };
    /// Probe-only tally of notched columns per step tier (outer, middle, inner).
    static WATER_GAP_TIERS: std::cell::Cell<[u32; 3]> = const { std::cell::Cell::new([0; 3]) };
}

pub(in crate::planetary) fn water_gap_notches_enabled() -> bool {
    WATER_GAP_FORCE.with(|f| f.get())
        .unwrap_or_else(|| WATER_GAP_NOTCHES_ON.load(std::sync::atomic::Ordering::Relaxed))
}

/// Run `f` with water-gap notches forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(in crate::planetary) fn with_water_gap_notches<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = WATER_GAP_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    WATER_GAP_FORCE.with(|c| c.set(prev));
    out
}

/// Start counting notched columns on this thread (read-only probes).
pub(in crate::planetary) fn water_gap_count_begin() {
    WATER_GAP_COUNT.with(|c| c.set(Some((0, 0.0, 0))));
    WATER_GAP_TIERS.with(|c| c.set([0; 3]));
}

/// Record one applied notch cut (metres) when a probe is counting; `bare`
/// marks a notch floor left showing bedrock instead of soil and `distance`
/// (metres from the channel) picks the step tier tallied.
pub(in crate::planetary) fn water_gap_record(cut: f64, bare: bool, distance: f64) {
    if !(cut > 0.0) { return; }
    WATER_GAP_COUNT.with(|c| if let Some((n, sum, b)) = c.get() {
        c.set(Some((n.saturating_add(1), sum + cut, b.saturating_add(u32::from(bare)))));
        let tier = water_gap_tier(distance);
        if tier > 0 {
            WATER_GAP_TIERS.with(|t| {
                let mut v = t.get();
                if let Some(slot) = v.get_mut(usize::from(tier - 1)) { *slot = slot.saturating_add(1); }
                t.set(v);
            });
        }
    });
}

/// Stop counting and return the notched column count, summed cut, the count
/// of notched columns showing bare bedrock and the per-tier column counts
/// (outer, middle, inner).
pub(in crate::planetary) fn water_gap_count_end() -> (u32, f64, u32, [u32; 3]) {
    let tiers = WATER_GAP_TIERS.with(|c| c.replace([0; 3]));
    let (n, sum, bare) = WATER_GAP_COUNT.with(|c| c.take()).unwrap_or((0, 0.0, 0));
    (n, sum, bare, tiers)
}

/// Step tier of a column `distance` metres from the channel: 3 innermost,
/// 1 outermost, 0 outside the notch half-width.
pub(in crate::planetary) fn water_gap_tier(distance: f64) -> u8 {
    if !distance.is_finite() { return 0; }
    let t = (1.0 - distance.max(0.0) / WATER_GAP_HALF_WIDTH_M).clamp(0.0, 1.0);
    (t * 3.0).ceil().clamp(0.0, 3.0) as u8
}

/// True when a column `distance` metres from the channel sits within 1 m of
/// an inner step edge of the notch (the risers between tiers 1/2 and 2/3),
/// so its notched top shows bare bedrock and the gap walls expose the beds.
pub(in crate::planetary) fn water_gap_riser(distance: f64) -> bool {
    if !distance.is_finite() || distance < 0.0 || distance >= WATER_GAP_HALF_WIDTH_M { return false; }
    let step = WATER_GAP_HALF_WIDTH_M / 3.0;
    (1..=2).any(|k| (distance - step * f64::from(k)).abs() < 1.0)
}

/// Water-gap tier edges wander with the rock instead of running parallel to
/// the channel: the distance used for tiers and risers is shifted by a seeded
/// -1.5 .. 1.5 m term at point `p` (about 9 m wavelength), never below 0.
/// Non-finite input passes through unchanged so callers keep rejecting it.
pub(in crate::planetary) fn water_gap_edge_distance(seed: u32, p: DVec3, distance: f64) -> f64 {
    if !distance.is_finite() { return distance; }
    let n = noise_at(p / 9.0, seed.wrapping_add(1741));
    let j = if n.is_finite() { 1.5 * n.clamp(-1.0, 1.0) } else { 0.0 };
    (distance + j).max(0.0)
}

/// Oblique water gaps have unequal walls: `side` is the cosine (-1 .. 1)
/// between the column's offset from the channel and the down-dip direction.
/// The down-dip wall cuts across the beds (scarp), so its tiers narrow toward
/// the channel; the up-dip wall follows the beds (slab) and its tiers widen.
/// Scales `distance` by 1 +- 0.35. Non-finite input passes through unchanged
/// (non-finite `side` reads as 0).
pub(in crate::planetary) fn water_gap_side_distance(distance: f64, side: f64) -> f64 {
    if !distance.is_finite() { return distance; }
    let a = if side.is_finite() { side.clamp(-1.0, 1.0) } else { 0.0 };
    (distance * (1.0 + 0.35 * a)).max(0.0)
}

/// The scarp wall of an oblique water gap cuts across the beds, so its notched
/// columns show bare bedrock from a 0.4 m cut (the slab wall keeps its soil
/// except on risers). `side` is the cosine toward down-dip as in
/// `water_gap_side_distance`; it counts as scarp from 0.5. Non-finite is false.
pub(in crate::planetary) fn water_gap_scarp_bare(applied: f64, side: f64) -> bool {
    applied.is_finite() && side.is_finite() && applied >= 0.4 && side >= 0.5
}

/// Deepest water-gap notch and its half-width either side of the channel, metres.
pub(in crate::planetary) const WATER_GAP_DEPTH_MAX_M: f64 = 4.5;
pub(in crate::planetary) const WATER_GAP_HALF_WIDTH_M: f64 = 14.0;

/// Stepped bedrock notch where a low-order channel crosses a tilted strike
/// ridge: `cross` is 0 along strike .. 1 straight across, `slope` the local
/// ground slope (the notch needs 0.25 or more). Depth is 2.7-4.5 m from a
/// seeded hash, cut in three flat tiers that narrow toward the channel so the
/// gap walls read as risers. Footprints above 4 m and channels 14 m or wider
/// are untouched. Returns 0 when nothing is cut.
pub(in crate::planetary) fn water_gap_notch_step(
    seed: u32, p: DVec3, slope: f64, footprint: f64, distance: f64, width: f64, cross: f64,
) -> f64 {
    if !(slope >= 0.25) || !(footprint <= 4.0) || !distance.is_finite() || !width.is_finite() || !cross.is_finite() {
        return 0.0;
    }
    if distance >= WATER_GAP_HALF_WIDTH_M || width >= 14.0 { return 0.0; }
    let across = smooth(0.5, 0.8, cross.clamp(0.0, 1.0));
    if across <= 0.0 { return 0.0; }
    let hash = 0.5 + 0.5 * noise_at(p / 23.0, seed.wrapping_add(1237));
    let depth = WATER_GAP_DEPTH_MAX_M * (0.6 + 0.4 * hash.clamp(0.0, 1.0));
    let tier = f64::from(water_gap_tier(distance)) / 3.0;
    let low_order = 1.0 - smooth(6.0, 14.0, width);
    let steep = smooth(0.25, 0.35, slope);
    (depth * tier * across * low_order * steep).clamp(0.0, WATER_GAP_DEPTH_MAX_M)
}

/// Water gaps hold their full notch where they saw through a resistant ridge
/// bed and open shallower over weak interbeds or fault gouge: `weakness` 0
/// (hard) .. 1 (weak) scales the notch 1.0 .. 0.6. Non-finite reads as hard.
pub(in crate::planetary) fn water_gap_ridge_factor(weakness: f64) -> f64 {
    let weak = if weakness.is_finite() { weakness.clamp(0.0, 1.0) } else { 0.0 };
    1.0 - 0.4 * weak
}

/// Water-gap treads settle on a hard bed: of the floors within 0.75 m of
/// `cut` (quarter-metre steps), keep the one whose rock just below is
/// hardest, so treads follow the bedding and risers cut across it.
/// `resist_below(cut)` is the bed resistance under a floor `cut` metres deep.
/// The current cut wins unless another floor is over 5 % harder; ties go to
/// the nearer floor. Missing or non-finite resistance leaves `cut` unchanged.
pub(in crate::planetary) fn water_gap_tread_snap(cut: f64, resist_below: impl Fn(f64) -> Option<f64>) -> f64 {
    if !(cut > 0.0) || !cut.is_finite() { return cut.max(0.0).min(WATER_GAP_DEPTH_MAX_M); }
    let Some(here) = resist_below(cut).filter(|r| r.is_finite()) else { return cut };
    let mut best = (cut, here);
    for k in [-1i32, 1, -2, 2, -3, 3] {
        let c = (cut + 0.25 * f64::from(k)).clamp(0.0, WATER_GAP_DEPTH_MAX_M);
        if let Some(r) = resist_below(c).filter(|r| r.is_finite())
            && r > best.1 && r > here * 1.05 + 1e-9
        {
            best = (c, r);
        }
    }
    best.0
}

pub(in crate::planetary) fn bed_incision_enabled() -> bool {
    BED_INCISION_FORCE.with(|f| f.get())
        .unwrap_or_else(|| BED_INCISION_ON.load(std::sync::atomic::Ordering::Relaxed))
}

thread_local! {
    /// Probe-only override of the bed incision switch on this thread (A/B probes).
    static BED_INCISION_FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// Probe-only tally of columns lowered by the bed incision and their
    /// summed cut in metres; `None` when no probe is counting.
    static BED_INCISION_COUNT: std::cell::Cell<Option<(u32, f64, u32)>> = const { std::cell::Cell::new(None) };
    /// Probe-only tally of cut columns inside the steep bank wall (riser band).
    static BED_INCISION_WALL: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// Count of cut columns that fell inside the bank wall band since the last
/// `bed_incision_count_begin`; `bed_incision_wall_end` takes and stops it.
pub(in crate::planetary) fn bed_incision_wall_end() -> u32 {
    BED_INCISION_WALL.with(|c| c.take()).unwrap_or(0)
}

/// Cut (metres) at or above which the incised floor shows bare bedrock.
pub(in crate::planetary) const BED_INCISION_BARE_M: f64 = 0.8;

/// Start counting bed-incised columns on this thread (read-only probes).
pub(in crate::planetary) fn bed_incision_count_begin() {
    BED_INCISION_COUNT.with(|c| c.set(Some((0, 0.0, 0))));
    BED_INCISION_WALL.with(|c| c.set(Some(0)));
}

/// Record one applied cut (metres) when a probe is counting; cuts of
/// `BED_INCISION_BARE_M` or more also count as bare-rock floors.
pub(in crate::planetary) fn bed_incision_record(cut: f64) {
    if !(cut > 0.0) { return; }
    let bare = u32::from(cut >= BED_INCISION_BARE_M);
    BED_INCISION_COUNT.with(|c| if let Some((n, sum, b)) = c.get() {
        c.set(Some((n.saturating_add(1), sum + cut, b.saturating_add(bare))));
    });
}

/// Stop counting and return the incised column count, summed cut and the
/// count of bare-rock floors.
pub(in crate::planetary) fn bed_incision_count_end() -> (u32, f64, u32) {
    BED_INCISION_COUNT.with(|c| c.take()).unwrap_or((0, 0.0, 0))
}

/// Run `f` with bed incision forced on or off on this thread only, then
/// restore the previous override. Callers must sample uncached columns.
pub(in crate::planetary) fn with_bed_incision<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let prev = BED_INCISION_FORCE.with(|c| c.replace(Some(on)));
    let out = f();
    BED_INCISION_FORCE.with(|c| c.set(prev));
    out
}

/// Extra bedrock cut beside a low-order channel on a slope of at least 0.12.
/// The step is 0.8-1.8 m deep, deeper where the bed is weak (`weakness` 0..1
/// plus a seeded hash), and the exposed bank widens with slope, all within
/// footprints of 4 m or less. Returns 0 when nothing is cut. `weakness` is
/// only evaluated inside the incision reach (it may read the rock column).
pub(in crate::planetary) fn bed_incision_step(
    seed: u32, p: DVec3, slope: f64, footprint: f64, distance: f64, width: f64,
    weakness: impl FnOnce() -> f64,
    strike: Option<&dyn Fn(f64) -> f64>,
) -> f64 {
    if !(slope >= 0.12) || !(footprint <= 4.0) || !distance.is_finite() || !width.is_finite() {
        return 0.0;
    }
    // Bank exposure widens on steeper flanks, capped so trunks stay untouched.
    let exposure = (width * (1.0 + 1.5 * smooth(0.12, 0.45, slope))).clamp(1.0, 12.0);
    let reach = exposure + 1.5;
    if distance >= reach { return 0.0; }
    let hash = 0.5 + 0.5 * noise_at(p / 19.0, seed.wrapping_add(1219));
    let weakness = weakness();
    let weakness = if weakness.is_finite() { weakness.clamp(0.0, 1.0) } else { 0.0 };
    let weak = (0.65 * weakness + 0.35 * hash).clamp(0.0, 1.0);
    let mut depth = 0.8 + 1.0 * weak;
    // `--channel-strike-incision`: depth factor from the reach's strike
    // alignment and bed contrast (given the clamped bed weakness).
    if let Some(factor) = strike {
        let f = factor(weakness);
        if f.is_finite() { depth *= f.clamp(0.65, 1.4); }
    }
    // Flat bedrock floor across the exposure, closed by a steep bank wall a
    // footprint-scaled 0.5-1.5 m wide so the step reads as a riser, not a ramp.
    let wall = (0.5 * footprint).clamp(0.5, 1.5);
    let floor = 1.0 - smooth(reach - wall, reach, distance);
    // Low-order tributaries only: the step fades out on channels wider than
    // 6 m and is gone by 14 m, so trunk banks keep their graded floor.
    let low_order = 1.0 - smooth(6.0, 14.0, width);
    let cut = depth * floor * low_order * smooth(0.12, 0.18, slope);
    if cut > 0.0 && distance > reach - wall {
        BED_INCISION_WALL.with(|c| if let Some(n) = c.get() { c.set(Some(n.saturating_add(1))); });
    }
    cut
}

/// Bed weakness (0 hard .. 1 soft) from the resistance of the bed exposed at
/// the channel floor (shale/clay ~0.65 soft, sandstone 1.05, limestone 1.65,
/// crystalline 1.9, basalt 2.6 hard), raised by fault damage where that is
/// weaker still.
pub(in crate::planetary) fn bed_incision_weakness(resistance: Option<f64>, fault_damage: f64) -> f64 {
    let fault = if fault_damage.is_finite() { fault_damage.clamp(0.0, 1.0) } else { 0.0 };
    let bed = resistance.filter(|r| r.is_finite()).map_or(0.0, |r| 1.0 - smooth(0.6, 2.0, r));
    bed.max(fault)
}

fn mobility(width: f64, grade: f64) -> f64 {
    (1.0 - smooth(0.009, 0.049, grade)) * smooth(1.7, 5.8, width)
}

pub(super) fn evolve(
    reach: &mut Reach, mesh: &Mesh, height: &[f64], erodibility: &[f64],
    runoff: f64, grade: f64, seed: u32, branching: bool,
) {
    let width = reach.start.width.max(reach.end.width);
    if branching && (width < 5.5 || grade >= 0.023) { return; }
    let freedom = mobility(width, grade);
    if freedom <= 0.0 { return; }
    let [a, b] = [reach.curve[0], reach.curve[reach.curve.len() - 1]];
    let length = a.distance(b);
    if length < 4.0 * width { return; }
    let valley_axis = std::array::from_fn(|i| {
        let at = i as f64 * 0.25 * (reach.curve.len() - 1) as f64;
        let j = (at as usize).min(reach.curve.len() - 2);
        reach.curve[j].lerp(reach.curve[j + 1], at - j as f64)
    });
    let across = (a + b).normalize().cross((b - a).normalize());
    let bound = (8.0 * width + 13.0).min(length * 0.34);
    let cycles = 18;
    let mut former: Vec<[f64; 3]> = Vec::new();
    for (steps, refinements) in [(12, cycles), (28, 12)] {
        let mut axes = Vec::with_capacity(steps + 1);
        let mut banks = Vec::with_capacity(steps + 1);
        let mut profile = Vec::with_capacity(steps + 1);
        for i in 0..=steps {
            let t = i as f64 / steps as f64;
            let original = t * (reach.curve.len() - 1) as f64;
            let j = (original as usize).min(reach.curve.len() - 2);
            let axis = reach.curve[j].lerp(reach.curve[j + 1], original - j as f64);
            let low = mesh.sample(height, axis.normalize());
            // Test bank heights along each transect. A nearby higher
            // terrace reduces migration toward that side.
            let support = |side: f64| {
                let mut span = 0.0;
                let mut previous_head = low;
                let limit = low + 2.5 + 5.0 * freedom;
                for f in [0.24, 0.48, 0.72, 1.0] {
                    let head = mesh.sample(height, (axis + across * (side * bound * f)).normalize());
                    if head > limit {
                        if branching {
                            let cross = (limit - previous_head) / (head - previous_head);
                            span += (bound * f - span) * cross;
                        }
                        break;
                    }
                    span = bound * f;
                    previous_head = head;
                }
                span
            };
            let limit = [support(-1.0), support(1.0)];
            let gate = (4.0 * t * (1.0 - t)).powi(2);
            let material_offsets = [-bound, -0.5 * bound, 0.0, 0.5 * bound, bound];
            let weakness = material_offsets.map(|m| {
                let point = axis + across * m;
                if branching {
                    mesh.sample(erodibility, point.normalize())
                        + 0.57 * noise_at(point / (8.0 * width).max(108.0), seed.wrapping_add(1203))
                } else { material(mesh, erodibility, point, seed) }
            });
            let old = if former.is_empty() { [0.0; 3] } else {
                let at = t * (former.len() - 1) as f64;
                let j = (at as usize).min(former.len() - 2);
                std::array::from_fn(|k| former[j][k] + (at - j as f64) * (former[j + 1][k] - former[j][k]))
            };
            axes.push(axis);
            banks.push(([-limit[0] * gate, limit[1] * gate], weakness, gate));
            profile.push(old);
        }
        let mut next = profile.clone();
        let run = length / steps as f64;
        let speed = (runoff / 950_000.0).powf(0.25).clamp(0.55, 2.0);
        let adjustment = if branching { 1.0 - (-run / (2.6 * width)).exp() } else { 0.34 };
        for _ in 0..refinements {
            let mut upstream_turn = 0.0;
            for i in 1..steps {
                let [centre, low, high] = profile[i];
                let before = axes[i - 1] + across * profile[i - 1][0];
                let here = axes[i] + across * centre;
                let after = axes[i + 1] + across * profile[i + 1][0];
                let turn = (after + before - 2.0 * here).dot(across) / run.max(1.0);
                let (limit, weakness, gate) = banks[i];
                let strength = |side: f64| {
                    let at = ((centre + side * width) / bound * 2.0 + 2.0).clamp(0.0, 4.0);
                    let j = (at as usize).min(3);
                    weakness[j] + (weakness[j + 1] - weakness[j]) * (at - j as f64)
                };
                // Flow reacts to the upstream bend with a lag. A local
                // curvature penalty prevents single-station kinks.
                let pressure = 2.25 * upstream_turn - 0.32 * turn + 3.5 * (strength(1.0) - strength(-1.0));
                upstream_turn += (turn - upstream_turn) * adjustment;
                let retreat = pressure.tanh() * (width * 0.51 * speed * freedom * gate);
                let smoothing = (profile[i - 1][0] + profile[i + 1][0] - 2.0 * centre) * 0.24;
                let moved = (centre + retreat + smoothing).clamp(limit[0], limit[1]);
                next[i] = [moved, low.min(moved), high.max(moved)];
            }
            std::mem::swap(&mut profile, &mut next);
        }
        if steps == 28 {
            if branching {
                // Bank motion below one channel width is unresolved at this
                // scale. Relax those offsets inside the solved valley limits.
                let rounds = (width / run).ceil().clamp(1.0, 4.0) as usize;
                for _ in 0..rounds {
                    for i in 1..steps {
                        let (limit, _, _) = banks[i];
                        next[i] = profile[i];
                        next[i][0] = (0.5 * profile[i][0] + 0.25 * (profile[i - 1][0] + profile[i + 1][0]))
                            .clamp(limit[0], limit[1]);
                    }
                    std::mem::swap(&mut profile, &mut next);
                }
            }
            reach.curve = axes.into_iter().zip(&profile).map(|(p, m)| on_sphere(p + across * m[0])).collect();
        }
        former = profile;
    }
    let swept = former.iter().map(|m| m[2] - m[1]).fold(0.0, f64::max);
    reach.broad_plain = swept > 0.75 * width && grade < 0.020;
    reach.valley = reach.valley.max(swept * 1.35 + width * 1.4 + 12.0);
    let banks = former.iter().map(|m| {
        let span = m[2] - m[1];
        // Eroded cross-section spread across the swept belt. The inner
        // shelf is capped by the local floodplain grade at sampling time.
        let fill = 0.45 * span * reach.start.depth / (span + 2.0 * width);
        [(span + 0.4 * width).min(0.78 * reach.valley), fill]
    }).collect();
    reach.migration = Some(Migration { valley_axis, banks });
    reach.curvature = (0..reach.curve.len()).map(|i| {
        if i == 0 || i + 1 == reach.curve.len() { return 0.0; }
        let a = reach.curve[i] - reach.curve[i - 1];
        let b = reach.curve[i + 1] - reach.curve[i];
        let normal = reach.curve[i].normalize().cross((a + b).normalize_or_zero());
        2.0 * (b.normalize_or_zero() - a.normalize_or_zero()).dot(normal)
            / (a.length() + b.length()).max(1.0)
    }).collect();
}
