//! An exposed crown needs a woody silhouette of its own. Grow rising,
//! asymmetric forks instead of exposing a skeleton meant to sit inside leaves.
use super::{Draw, MAX_SEGMENTS, Segment, Structure, TreeProfile, WorldSampleConfig};
use glam::{Vec3, Vec3Swizzles};
use std::f32::consts::TAU;

pub(super) fn grow(
    tree: &mut Structure,
    cfg: &WorldSampleConfig,
    profile: &TreeProfile,
    seed: u32,
) {
    let scale = cfg.voxel_meters();
    let top = tree.wood_top().max(cfg.world_y(profile.trunk_h) * 0.90);
    let reach = (tree.reach() - 0.18).clamp(2.0, 21.5);
    let radius = tree.segments[0].ra.max(0.15);
    let mut rng = Draw {
        cell: (profile.cell_x, profile.cell_z),
        seed: seed ^ 0x8518_c74d,
        n: 0,
    };
    let turn = rng.next() * TAU;
    let lean = horizontal(turn + 0.75) * reach * rng.range(0.17, 0.29);
    let sweep = horizontal(turn - 1.25) * reach * rng.range(0.05, 0.13);

    tree.leafless = true;
    tree.cluster_count = 0;
    tree.segment_count = 0;
    tree.group_count = 0;
    let mut crown = Crown {
        tree,
        top,
        reach,
        scale,
    };

    let heights: [f32; 7] = [-0.01, 0.24, 0.43, 0.59, 0.73, 0.87, 1.0];
    let stem = heights.map(|t| {
        let bow = t.clamp(0.0, 1.0);
        lean * bow.powf(1.18) + sweep * (bow * std::f32::consts::PI).sin() + Vec3::Y * (top * t)
    });
    let bole_radius = |t: f32| radius * (0.018 + 0.982 * (1.0 - t.clamp(0.0, 1.0)).powf(0.93));
    for i in 0..stem.len() - 1 {
        crown.segment(
            stem[i],
            stem[i + 1],
            bole_radius(heights[i]),
            bole_radius(heights[i + 1]),
            i > 2,
        );
    }
    crown.finish_group(0);

    // Lower scaffold limbs carry more spread; upper forks compete with the
    // leader. The stagger makes open sectors through the full tree height.
    for (i, (lo, hi)) in [(1, 2), (2, 3), (3, 4), (4, 5), (3, 4)]
        .into_iter()
        .enumerate()
    {
        let station = rng.range(0.20, 0.82);
        let h = heights[lo] + (heights[hi] - heights[lo]) * station;
        let start = stem[lo].lerp(stem[hi], station);
        let angle = turn + i as f32 * 2.399_963 + rng.range(-0.28, 0.28);
        let outward = horizontal(angle);
        let spread = reach * (1.01 - 0.65 * h) * rng.range(0.74, 1.02);
        let rising = (top * (0.36 + 0.08 * rng.next())).min(top * (0.98 - h));
        let tip = start + outward * spread + Vec3::Y * rising;
        let first = crown.tree.segment_count;
        crown.limb(
            start,
            tip,
            outward,
            bole_radius(h) * rng.range(0.51, 0.66),
            &mut rng,
        );
        crown.finish_group(first);
    }
}

struct Crown<'a> {
    tree: &'a mut Structure,
    top: f32,
    reach: f32,
    scale: f32,
}

impl Crown<'_> {
    fn limit(&self, point: Vec3) -> Vec3 {
        let radial = point.xz();
        let xz = radial.clamp_length_max(self.reach);
        Vec3::new(xz.x, point.y.min(self.top), xz.y)
    }

    fn segment(&mut self, a: Vec3, b: Vec3, ra: f32, rb: f32, twig: bool) {
        let b = self.limit(b);
        if self.tree.segment_count == MAX_SEGMENTS || a.distance_squared(b) < 1e-5 {
            return;
        }
        self.tree.segments[self.tree.segment_count] = Segment {
            a,
            b,
            ra,
            rb,
            twig,
            ..Segment::default()
        };
        self.tree.segment_count += 1;
    }

    fn finish_group(&mut self, first: usize) {
        if first == self.tree.segment_count {
            return;
        }
        let group = &mut self.tree.groups[self.tree.group_count];
        group.segments = (first as u8, self.tree.segment_count as u8);
        group.clusters = (0, 0);
        self.tree.group_count += 1;
    }

    fn limb(&mut self, start: Vec3, end: Vec3, outward: Vec3, radius: f32, rng: &mut Draw) {
        let tip = self.limit(end);
        let delta = tip - start;
        let side = outward.cross(Vec3::Y);
        let points = [
            start,
            self.limit(start + delta * 0.36 + Vec3::Y * delta.y * 0.18),
            self.limit(start + delta * 0.72 + side * delta.length() * rng.range(-0.08, 0.14)),
            tip,
        ];
        let radii = [radius, radius * 0.69, radius * 0.37, radius * 0.08];
        for i in 0..3 {
            self.segment(points[i], points[i + 1], radii[i], radii[i + 1], true);
        }

        // Metre grids can't show the smallest fork. Skip it while generating
        // the skeleton, rather than voxelizing it into another fat stub.
        let count = if self.scale <= 0.5 { 3 } else { 2 };
        let lean = if rng.next() > 0.5 { 1.0 } else { -1.0 };
        for i in 0..count {
            let station = rng.range(0.56, 0.89);
            let at = points[i].lerp(points[i + 1], station);
            let r = (radii[i] + (radii[i + 1] - radii[i]) * station) * 0.58;
            let sign = if i == 1 { -lean } else { lean };
            let out = (outward * rng.range(0.36, 0.58) + side * sign).normalize();
            let span = delta.length() * (0.50 - i as f32 * 0.10) * rng.range(0.72, 1.04);
            self.fork(at, out, span, r, rng);
        }
    }

    fn fork(&mut self, start: Vec3, outward: Vec3, span: f32, radius: f32, rng: &mut Draw) {
        let climb = Vec3::Y * rng.range(0.78, 1.32);
        let mid = self.limit(start + (outward + climb) * (span * 0.49));
        let tip = self.limit(start + (outward + climb * 1.29) * (span * 0.88));
        self.segment(start, mid, radius, radius * 0.62, true);
        self.segment(mid, tip, radius * 0.62, radius * 0.15, true);
        let side = outward.cross(Vec3::Y);
        for sign in [-1.0, 1.0] {
            let at = mid.lerp(tip, if sign < 0.0 { 0.21 } else { 0.65 });
            let direction = outward * 0.57
                + side * (sign * rng.range(0.56, 0.86))
                + Vec3::Y * rng.range(0.81, 1.30);
            let extent = span * rng.range(0.42, 0.64);
            let end = self.limit(at + direction * extent);
            if self.scale <= 0.5 && extent > self.scale * 1.6 {
                let bend = self.limit(at + direction * (extent * 0.54) - Vec3::Y * extent * 0.12);
                self.segment(at, bend, radius * 0.30, radius * 0.18, true);
                self.segment(bend, end, radius * 0.18, radius * 0.04, true);
            } else {
                self.segment(at, end, radius * 0.30, radius * 0.04, true);
            }
        }
    }
}

fn horizontal(angle: f32) -> Vec3 {
    let (sin, cos) = angle.sin_cos();
    Vec3::new(cos, 0.0, sin)
}
