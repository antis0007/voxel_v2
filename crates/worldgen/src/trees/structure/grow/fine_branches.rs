//! Metre-based crown variation and distal shoots attached to the woody skeleton.
use super::{MAX_SEGMENTS, Segment, Structure, TreeProfile, WorldSampleConfig};
use crate::{hash2, hash3};
use glam::{Vec3, Vec3Swizzles};

pub(super) fn refine(tree: &mut Structure, cfg: &WorldSampleConfig, profile: &TreeProfile) {
    if cfg.generator_version < engine_voxel::FINE_TREE_BRANCHES_GENERATOR || tree.group_count == 0 {
        return;
    }
    let seed = cfg.seed.wrapping_add(333_071);
    let roll = hash2(profile.cell_x, profile.cell_z, seed);
    let bare_share = if profile.conifer { 0.022 } else { 0.043 };
    let leafless = roll < bare_share;
    if leafless && cfg.generator_version >= engine_voxel::FORKED_BARE_TREES_GENERATOR {
        super::bare::grow(tree, cfg, profile, seed);
        return;
    }
    let scale = cfg.voxel_meters();
    // Individual limbs share a growth bias. Vary the thickness of the local
    // leaf masses independently and keep their attachment points close to the
    // branch that originally carried them.
    let reach = (tree.reach() + 0.55).min(21.8);
    let top = tree.top().max(tree.wood_top()) + 0.7;
    if !leafless {
        for (index, group) in tree.groups[..tree.group_count].iter().enumerate() {
            let bias = hash3(profile.cell_x, index as i32, profile.cell_z, seed ^ 0x1873);
            for i in group.clusters.0 as usize..group.clusters.1 as usize {
                let cluster = &mut tree.clusters[i];
                let variation = hash3(profile.cell_x, i as i32, profile.cell_z, seed ^ 0x971d);
                let radii = cluster.r * Vec3::new(0.89 + 0.23 * bias, 0.73 + 0.43 * variation, 0.83 + 0.28 * (1.0 - bias));
                let shift = (variation - 0.5) * cluster.r.min_element().min(0.9) * 0.45;
                let centre = cluster.c + cluster.side * shift;
                if centre.xz().length() + radii.max_element() * 1.04 + 0.35 < reach && centre.y + radii.y < top {
                    cluster.c = centre;
                    cluster.r = radii;
                }
            }
        }
        tree.detailed_lobes = true;
    }

    if scale <= 0.5 || leafless {
        sprout(tree, profile, seed, scale, reach, top);
    }
    if leafless {
        tree.leafless = true;
        tree.cluster_count = 0;
        for group in &mut tree.groups[..tree.group_count] {
            group.clusters = (0, 0);
        }
    }
}

fn sprout(tree: &mut Structure, profile: &TreeProfile, seed: u32, scale: f32, reach: f32, top: f32) {
    let original = tree.segments;
    let mut extra = MAX_SEGMENTS - tree.segment_count;
    let crown_base = profile.trunk_h as f32 * scale * 0.25;
    tree.segment_count = 0;
    for (index, group) in tree.groups[..tree.group_count].iter_mut().enumerate() {
        let start = group.segments.0 as usize;
        let end = group.segments.1 as usize;
        let segments = &original[start..end];
        let next = tree.segment_count + segments.len();
        tree.segments[tree.segment_count..next].copy_from_slice(segments);
        group.segments.0 = tree.segment_count as u8;
        tree.segment_count = next;
        // Reserve space for later primary limbs instead of spending every
        // shoot on the first group. The trunk/leader is allowed shorter spurs.
        let allowance = extra / (tree.group_count - index);
        let mut added = 0;
        for (local, branch) in segments.iter().enumerate().rev() {
            if added >= allowance { break; }
            let length = branch.a.distance(branch.b);
            if length < scale * 1.45 || branch.b.y < crown_base || branch.rb > 0.24 {
                continue;
            }
            if segments[local + 1..].iter().any(|child| child.a.distance_squared(branch.b) < 1e-7) {
                continue;
            }
            let roll = hash3(profile.cell_x, (start + local) as i32, profile.cell_z, seed ^ 0x2829);
            let forward = (branch.b - branch.a).normalize();
            let side = forward.cross(Vec3::Y).normalize_or(Vec3::X);
            for sign in [1.0, -1.0] {
                if added >= allowance { break; }
                let begin = branch.a.lerp(branch.b, if sign > 0.0 { 0.72 } else { 0.46 });
                let out = (forward * 0.83 + side * (sign * (0.48 + roll * 0.34)) + Vec3::Y * (0.06 + roll * 0.29)).normalize();
                let span = (length * (0.39 + roll * 0.22) * if sign > 0.0 { 1.0 } else { 0.78 })
                    .clamp(scale * 1.30, (scale * 1.30).max(1.45));
                let tip = begin + out * span;
                if tip.xz().length() > reach || tip.y > top { continue; }
                let base_radius = (branch.ra + (branch.rb - branch.ra) * 0.65) * 0.59;
                tree.segments[tree.segment_count] = Segment {
                    a: begin, b: tip, ra: base_radius, rb: base_radius * 0.27,
                    twig: true, ..Segment::default()
                };
                tree.segment_count += 1;
                added += 1;
            }
        }
        extra -= added;
        group.segments.1 = tree.segment_count as u8;
    }
}
