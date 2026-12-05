//! Versioned tree forms with tapered woody structure and connected crown masses.
use super::{BlockId, IVec3, TreeProfile, WorldSampleConfig, hash2, hash3, landscape};
use glam::Vec3Swizzles;

mod forms;
pub(crate) mod foliage;
pub(crate) mod giant;
mod skeleton;
pub(crate) mod structure;
mod woodland;
mod conifer;
mod relict;
mod stands;
pub(crate) mod roots;
pub(crate) mod rainforest;
mod old_growth;
pub(super) mod habitats;
pub use habitats::WOODLAND_HABITAT_PREVIEW;
use stands::age as stand_age;
#[cfg(test)]
mod species_tests;
/// Dormant: every tree keeps a visible, tapered bole below a lifted crown
/// (`trunk` fixes in this module). Claimed in docs/worldgen/GENERATOR_GATES.md.
pub const TRUNK_GATE: u32 = engine_voxel::TRUNK_FORMS_GENERATOR;

/// Listed, not `>=`: 715 and other dormant lines above 713 fork from 702 and
/// must not pick this up. Widen to `>=` when the gate becomes the default.
pub fn uses_trunk_forms(version: u32) -> bool {
    // 715 (soil profiles) is built on 713 and keeps its trunk fixes.
    version == TRUNK_GATE || version == engine_voxel::SOIL_PROFILES_GENERATOR
}
pub(crate) use forms::TreeForm;

pub(super) fn profile(cfg: &WorldSampleConfig, tree: &mut TreeProfile) {
    if !habitats::active(cfg) {
        let climate = landscape::sample(cfg, tree.anchor_x, tree.anchor_z);
        profile_at_site(cfg, tree, climate);
        return;
    }
    // Resolve dimensions at the finest supported scale before rounding them
    // to the destination lattice. Anchoring and placement use the real column.
    let design = WorldSampleConfig { voxel_scale: engine_core::VoxelScalePreset::QuarterMeter, ..*cfg };
    let climate = habitats::site(cfg, tree);
    let mut shape = *tree;
    (shape.anchor_x, shape.anchor_z) = crate::tree_anchor(&design, tree.cell_x, tree.cell_z);
    shape.ground_y = design.blocks_for_height(climate.height);
    profile_at_site(&design, &mut shape, climate);
    tree.form = shape.form;
    tree.conifer = shape.conifer;
    tree.trunk_h = cfg.blocks_for_span(design.world_y(shape.trunk_h));
    tree.canopy_radius = cfg.blocks_for_span(design.world_x(shape.canopy_radius));
    tree.canopy_height = cfg.blocks_for_span(design.world_y(shape.canopy_height));
    tree.branch_count = shape.branch_count;
    tree.branch_len = cfg.blocks_for_span(design.world_x(shape.branch_len));
    tree.branch_start_y = tree.ground_y + cfg.blocks_for_span(design.world_y(shape.branch_start_y - shape.ground_y));
}

pub(super) fn profile_lod(cfg: &WorldSampleConfig, tree: &mut TreeProfile, footprint: f32) {
    if habitats::active(cfg) {
        profile(cfg, tree);
    } else {
        let climate = landscape::preview_landscape_lod(cfg, tree.anchor_x, tree.anchor_z, footprint);
        profile_at_site(cfg, tree, climate);
    }
}

pub(super) fn profile_from_landscape(cfg: &WorldSampleConfig, tree: &mut TreeProfile, climate: landscape::Landscape) {
    if habitats::active(cfg) {
        profile(cfg, tree);
    } else {
        profile_at_site(cfg, tree, climate);
    }
}

fn profile_at_site(cfg: &WorldSampleConfig, tree: &mut TreeProfile, climate: landscape::Landscape) {
    let age = stand_age(cfg, tree);
    let age = if habitats::watershed(cfg) { habitats::cohort(cfg, tree, age) } else { age };
    let species = hash2(
        tree.cell_x.div_euclid(3),
        tree.cell_z.div_euclid(3),
        cfg.seed.wrapping_add(12037),
    );
    let individual_form = hash2(tree.cell_x, tree.cell_z, cfg.seed.wrapping_add(12073));
    if rainforest::active(cfg) && climate.biome == landscape::Biome::Rainforest {
        rainforest::profile(cfg, tree, &climate, age, individual_form);
        return;
    }
    if relict::profile(cfg, tree, &climate, age, individual_form) { return; }
    if habitats::profile(cfg, tree, &climate, age, individual_form) { return; }
    if old_growth::profile(cfg, tree, &climate, age, individual_form) { return; }
    tree.conifer = climate.temperature < 0.32 || (climate.moisture > 0.55 && species < 0.28);
    if cfg.generator_version >= 7 {
        if tree.conifer {
            // Taller spruce and fir silhouettes with enough breadth to read as
            // woodland crowns instead of thin voxel spikes at one-metre scale.
            tree.trunk_h = cfg.blocks_for_span(12.0 + age * 15.0);
            tree.canopy_radius = cfg.blocks_for_span(3.2 + age * 2.6);
            tree.canopy_height = cfg.blocks_for_span(1.0);
            tree.branch_start_y = tree.ground_y + cfg.blocks_for_span(3.2 + age * 2.0);
        } else {
            // Columnar, spreading and irregular broadleaf forms occupy distinct
            // canopy proportions while keeping the existing low-cost branch loop.
            let form_seed = if cfg.generator_version >= 8 {
                individual_form
            } else {
                species
            };
            let form = if form_seed > 0.76 {
                0
            } else if form_seed < 0.27 {
                1
            } else {
                2
            };
            tree.trunk_h = cfg.blocks_for_span(match form {
                0 => 10.0 + age * 8.0,
                1 => 6.0 + age * 4.0,
                _ => 8.0 + age * 9.0,
            });
            tree.canopy_radius = cfg.blocks_for_span(match form {
                0 => 2.8 + age * 1.8,
                1 => 4.8 + age * 2.8,
                _ => 3.5 + age * 2.8,
            });
            tree.canopy_height = cfg.blocks_for_span(match form {
                0 => 6.0 + age * 3.2,
                1 => 4.2 + age * 3.0,
                _ => 5.4 + age * 4.0,
            });
            tree.branch_start_y = tree.ground_y + cfg.blocks_for_span(3.0 + age * 1.8);
        }
        tree.branch_count = if cfg.generator_version >= 8 {
            4 + (individual_form * 5.0) as i32
        } else {
            5 + (age * 4.0) as i32
        };
        tree.branch_len = (tree.canopy_radius as f32 * 0.76) as i32;
        if cfg.generator_version >= 9 {
            tree.trunk_h = (tree.trunk_h as f32 * 0.72).round().max(3.0) as i32;
            tree.canopy_radius = (tree.canopy_radius as f32 * 0.82).round().max(2.0) as i32;
            tree.canopy_height = (tree.canopy_height as f32 * 0.78).round().max(1.0) as i32;
            tree.branch_len = (tree.canopy_radius as f32 * 0.76) as i32;
        }
        if cfg.generator_version >= 10 {
            use landscape::Biome;
            match climate.biome {
                Biome::Savanna => {
                    tree.conifer = false;
                    tree.trunk_h = cfg.blocks_for_span(5.0 + age * 3.0);
                    tree.canopy_radius = cfg.blocks_for_span(4.0 + age * 2.0);
                    tree.canopy_height = cfg.blocks_for_span(2.0 + age);
                }
                Biome::Rainforest => {
                    tree.conifer = false;
                    tree.trunk_h = cfg.blocks_for_span(11.0 + age * 7.0);
                    tree.canopy_radius = cfg.blocks_for_span(4.0 + age * 2.0);
                    tree.canopy_height = cfg.blocks_for_span(5.0 + age * 3.0);
                }
                Biome::Heathland => {
                    tree.trunk_h = cfg.blocks_for_span(2.5 + age * 2.0);
                    tree.canopy_radius = cfg.blocks_for_span(1.5 + age);
                    tree.canopy_height = cfg.blocks_for_span(2.0 + age);
                }
                Biome::Fen => {
                    tree.conifer = false;
                    tree.trunk_h = cfg.blocks_for_span(4.0 + age * 3.0);
                    tree.canopy_radius = cfg.blocks_for_span(3.0 + age * 1.5);
                    tree.canopy_height = cfg.blocks_for_span(3.5 + age * 2.0);
                }
                _ => {}
            }
            let branch_fraction = if cfg.generator_version >= 11 && tree.conifer {
                0.18
            } else {
                0.55
            };
            tree.branch_start_y = tree.ground_y + (tree.trunk_h as f32 * branch_fraction) as i32;
            tree.branch_len = (tree.canopy_radius as f32 * 0.76) as i32;
        }
        if cfg.generator_version >= 33 {
            forms::choose(cfg, tree, &climate, age, species, individual_form);
        }
        if cfg.generator_version >= 45 { woodland::profile(cfg, tree, age); }
        if conifer::applies(cfg, tree) { conifer::profile(cfg, tree, age); }
        return;
    }
    if tree.conifer {
        tree.trunk_h = cfg.blocks_for_span(10.0 + age * 13.0);
        tree.canopy_radius = cfg.blocks_for_span(2.4 + age * 2.1);
        tree.canopy_height = cfg.blocks_for_span(1.0);
        tree.branch_start_y = tree.ground_y + cfg.blocks_for_span(2.2 + age * 1.5);
    } else {
        // Three stable broadleaf silhouettes: narrow, high crowns; spreading
        // crowns with a short trunk; and irregular, taller woodland crowns.
        let form = if species > 0.72 {
            0
        } else if species < 0.30 {
            1
        } else {
            2
        };
        tree.trunk_h = cfg.blocks_for_span(match form {
            0 => 8.0 + age * 6.0,
            1 => 5.0 + age * 3.5,
            _ => 6.5 + age * 7.0,
        });
        tree.canopy_radius = cfg.blocks_for_span(match form {
            0 => 2.0 + age * 1.1,
            1 => 3.8 + age * 2.0,
            _ => 2.8 + age * 2.3,
        });
        tree.canopy_height = cfg.blocks_for_span(match form {
            0 => 5.2 + age * 2.1,
            1 => 3.2 + age * 1.8,
            _ => 4.0 + age * 3.0,
        });
        tree.branch_start_y = tree.ground_y + cfg.blocks_for_span(2.5 + age * 1.4);
    }
    tree.branch_count = 5 + (age * 4.0) as i32;
    tree.branch_len = (tree.canopy_radius as f32 * 0.72) as i32;
}

fn distance_to_segment(p: glam::Vec3, a: glam::Vec3, b: glam::Vec3) -> (f32, f32) {
    let delta = b - a;
    let t = ((p - a).dot(delta) / delta.length_squared().max(0.001)).clamp(0.0, 1.0);
    ((p - a - delta * t).length(), t)
}

pub(super) fn block(cfg: &WorldSampleConfig, tree: TreeProfile, p: IVec3) -> BlockId {
    use glam::Vec3;
    if tree.form == TreeForm::Giant { return giant::block(cfg, &tree, p); }
    if structure::applies(cfg, &tree) {
        return structure::block(cfg, &tree, p);
    }
    if conifer::applies(cfg, &tree) { return conifer::block(cfg, &tree, p); }
    if matches!(tree.form, TreeForm::Cycad | TreeForm::Fungal | TreeForm::Redwood) {
        return relict::block(cfg, &tree, p);
    }
    let scale = cfg.voxel_meters();
    let q = (p - IVec3::new(tree.anchor_x, tree.ground_y, tree.anchor_z)).as_vec3() * scale;
    let height = tree.trunk_h as f32 * scale;
    let radius = tree.canopy_radius as f32 * scale;
    let crown_h = tree.canopy_height as f32 * scale;
    if woodland::applies(cfg, &tree) { return woodland::block(cfg, &tree, p); }
    // Bound every lobe and limb before doing branch work, including lean.
    if q.y <= 0.0 || q.y > height + crown_h || q.x.abs().max(q.z.abs()) > radius * 1.55 + 1.0 + foliage::pad(cfg) {
        return BlockId::Air;
    }
    let relief = foliage::Relief::of(cfg, &tree);
    let age = hash2(tree.cell_x, tree.cell_z, cfg.seed.wrapping_add(12011));
    let lean = Vec3::new(tree.lean_x as f32, 0.0, tree.lean_z as f32) * (0.3 + age * 0.45);
    let trunk_center = lean * (q.y / height).clamp(0.0, 1.0).powi(2);
    let stem = 0.23 + age * 0.19;
    let flare = (1.0 - q.y / 1.2).max(0.0) * 0.30;
    let trunk_r = (stem * (1.0 - 0.60 * q.y / height) + flare).max(scale * 0.56);
    // Woody leaders end inside the leafy crown. Letting the trunk run to the
    // mathematical cone tip exposed metres of bare log at coarse voxel sizes.
    let whorled = tree.conifer && tree.form == TreeForm::Classic;
    let wood_top = if whorled { height * 0.68 } else { height };
    if q.y <= wood_top && (q - trunk_center).xz().length_squared() <= trunk_r * trunk_r {
        return BlockId::Log;
    }
    let rotation =
        hash2(tree.cell_x, tree.cell_z, cfg.seed.wrapping_add(12049)) * std::f32::consts::TAU;
    // Keep saved v10 worlds stable; v11 opens the crown into branch groups.
    let open_crown = cfg.generator_version >= 11;
    let frame = || forms::Frame {
        q,
        lean,
        stem,
        height,
        radius,
        crown_h,
        rotation,
        scale,
        relief,
    };
    match tree.form {
        TreeForm::Umbrella => return forms::umbrella(cfg, &tree, p, &frame()),
        TreeForm::Weeping => return forms::weeping(cfg, &tree, p, &frame()),
        TreeForm::Classic | TreeForm::HighCrown | TreeForm::Giant
        | TreeForm::Cycad | TreeForm::Fungal | TreeForm::Redwood
        | TreeForm::Rainforest | TreeForm::RainforestPalm | TreeForm::RainforestFig | TreeForm::OldOak
        | TreeForm::CloudCrown | TreeForm::PlateauCrown | TreeForm::Aspen | TreeForm::Cypress | TreeForm::Acacia => {}
    }
    if whorled {
        let base = (tree.branch_start_y - tree.ground_y) as f32 * scale;
        if q.y < base || q.y > height + scale {
            return BlockId::Air;
        }
        let t = ((q.y - base) / (height + scale - base)).clamp(0.0, 1.0);
        let spacing = 1.55 + age * 0.45;
        let tier = (q.y - base) / spacing;
        let whorl = tier.floor() as i32;
        let variation = hash3(
            tree.cell_x,
            whorl,
            tree.cell_z,
            cfg.seed.wrapping_add(12071),
        );
        let shelf = (1.0 - tier.fract()).powf(0.65);
        let angle = q.z.atan2(q.x) + rotation + whorl as f32 * 0.83;
        let scallop = if open_crown {
            // Unequal branch fans break the lathed Christmas-tree silhouette.
            // The dense inner leader stays connected at every voxel scale.
            0.79 + (angle * 5.0).sin() * 0.14 + (angle * 3.0 + variation * 5.0).sin() * 0.10
        } else {
            0.92 + (angle * 5.0).sin() * 0.08
        };
        let r = radius
            * (1.0 - t).powf(0.78)
            * (0.62 + shelf * 0.38)
            * (0.91 + variation * 0.16)
            * scallop;
        let whorl_r = r.max(scale * 0.56);
        let outside = (q - trunk_center).xz().length() - whorl_r;
        let leaf = match relief {
            Some(relief) => relief.shell(q, scale, outside, whorl_r, foliage::NEEDLES),
            None => outside <= 0.0,
        };
        return if leaf { BlockId::PineLeaves } else { BlockId::Air };
    }
    let crown = Vec3::new(lean.x, height - 0.1, lean.z);
    let core_width = if open_crown { 0.46 } else { 0.70 };
    let core_height = if open_crown { 0.54 } else { 0.68 };
    let mut field = ((q - crown)
        / Vec3::new(
            radius * core_width,
            crown_h * core_height,
            radius * core_width,
        ))
    .length_squared();
    let mut size = (radius * core_width).min(crown_h * core_height);
    for limb in 0..tree.branch_count {
        let variation = hash3(tree.cell_x, limb, tree.cell_z, cfg.seed.wrapping_add(12083));
        let angle = rotation + limb as f32 * 2.399963;
        let reach = radius * (0.48 + variation * 0.23);
        let branch_height = limb as f32 / tree.branch_count as f32 * (height * 0.23);
        let vertical_breakup = if cfg.generator_version >= 8 {
            (variation - 0.5) * height * 0.10
        } else {
            0.0
        };
        let start_y =
            (tree.branch_start_y - tree.ground_y) as f32 * scale + branch_height + vertical_breakup;
        let start = Vec3::new(lean.x, 0.0, lean.z) * (start_y / height).powi(2) + Vec3::Y * start_y;
        let tip_height = if open_crown {
            (variation - 0.55) * crown_h * 0.95
        } else {
            (variation - 0.20) * crown_h * 0.48
        };
        let tip = crown + Vec3::new(angle.cos() * reach, tip_height, angle.sin() * reach);
        let (distance, along) = distance_to_segment(q, start, tip);
        let wood_r =
            (stem * (0.65 - along * 0.40)).max(scale * if open_crown { 0.53 } else { 0.73 });
        if distance <= wood_r {
            return BlockId::Log;
        }
        // Each woody endpoint sits inside a leafy lobe; no detached balls or
        // exposed radiating sticks. Unequal lobes give each crown a silhouette.
        let lobe_variation = if cfg.generator_version >= 8 {
            0.24
        } else {
            0.11
        };
        let lobe = if open_crown {
            Vec3::new(
                radius * (0.32 + variation * 0.17),
                crown_h * (0.31 + variation * 0.19),
                radius * (0.30 + variation * 0.20),
            )
        } else {
            Vec3::new(
                radius * (0.43 + variation * lobe_variation),
                crown_h * (0.44 + variation * (lobe_variation + 0.03)),
                radius * (0.40 + variation * (lobe_variation + 0.03)),
            )
        };
        let f = ((q - tip - Vec3::Y * crown_h * 0.12) / lobe).length_squared();
        if f < field {
            field = f;
            size = lobe.min_element();
        }
    }
    if let Some(relief) = relief {
        let leaf = relief.leaf(q, scale, field, size, foliage::OPEN);
        return match (leaf, tree.conifer) {
            (false, _) => BlockId::Air,
            (true, true) => BlockId::PineLeaves,
            (true, false) => BlockId::Leaves,
        };
    }
    // Low-frequency edge breakup removes spherical surfaces without noisy
    // per-voxel holes throughout the canopy interior.
    let grain = cfg.blocks_for_span(0.85).max(1);
    let edge = hash3(
        p.x.div_euclid(grain),
        p.y.div_euclid(grain),
        p.z.div_euclid(grain),
        cfg.seed.wrapping_add(12109),
    );
    let threshold = if open_crown {
        0.83 + edge * 0.24
    } else {
        0.94 + edge * 0.12
    };
    if field < threshold {
        // High-crowned pines reuse the open broadleaf crown with needles.
        if tree.conifer { BlockId::PineLeaves } else { BlockId::Leaves }
    } else {
        BlockId::Air
    }
}

/// `crown_reach` and `crown_top` together; skeleton crowns are built once.
pub(super) fn crown_bounds(cfg: &WorldSampleConfig, tree: &TreeProfile) -> (f32, f32) {
    if tree.form == TreeForm::Giant {
        return giant::bounds(cfg, tree);
    }
    woodland::bounds(cfg, tree).unwrap_or_else(|| (crown_reach(cfg, tree), crown_top(cfg, tree)))
}

pub(super) fn is_tall_redwood(cfg: &WorldSampleConfig, tree: &TreeProfile) -> bool {
    conifer::tall_redwood(cfg, tree)
}

/// Horizontal distance (metres) from the anchor to the outermost leaf this tree
/// can place. Mirrors `block()` limb by limb with the same hashes, so the LOD
/// proxy can cover exactly the footprint the voxel crown occupies.
pub(super) fn crown_reach(cfg: &WorldSampleConfig, tree: &TreeProfile) -> f32 {
    if tree.form == TreeForm::Giant { return giant::bounds(cfg, tree).0; }
    if let Some((reach, _)) = woodland::bounds(cfg, tree) { return reach; }
    // Skeleton bounds already include relief; every other crown pads its envelope.
    smooth_reach(cfg, tree) + foliage::pad(cfg)
}

fn smooth_reach(cfg: &WorldSampleConfig, tree: &TreeProfile) -> f32 {
    use glam::Vec2;
    let scale = cfg.voxel_meters();
    let radius = tree.canopy_radius as f32 * scale;
    if conifer::applies(cfg, tree) { return radius * 1.15 + scale; }
    if woodland::applies(cfg, tree) { return radius * 1.35 + scale; }
    // `block()` offsets the crown by the lean in metres, not voxels.
    let age = hash2(tree.cell_x, tree.cell_z, cfg.seed.wrapping_add(12011));
    let lean = Vec2::new(tree.lean_x as f32, tree.lean_z as f32) * (0.3 + age * 0.45);
    let lean_len = lean.length();
    if let Some(reach) = forms::crown_reach(cfg, tree, radius, lean_len) {
        return reach;
    }
    if tree.conifer && tree.form == TreeForm::Classic {
        // Whorl envelope: radius * (0.91..1.07) * scallop(<=1.03); bounded, not sampled.
        return lean_len + radius * 1.10 + 0.5 * scale;
    }
    let open_crown = cfg.generator_version >= 11;
    let core_width = if open_crown { 0.46 } else { 0.70 };
    // Leaves are `field < threshold` on the ellipsoids, and the threshold reaches
    // 0.83 + 0.24 (open crowns) or 0.94 + 0.12, so the surface sits at sqrt(1.07).
    let threshold_reach = if open_crown { 1.07f32.sqrt() } else { 1.06f32.sqrt() };
    let mut reach = lean_len + radius * core_width * threshold_reach;
    let rotation =
        hash2(tree.cell_x, tree.cell_z, cfg.seed.wrapping_add(12049)) * std::f32::consts::TAU;
    for limb in 0..tree.branch_count {
        let variation = hash3(tree.cell_x, limb, tree.cell_z, cfg.seed.wrapping_add(12083));
        let angle = rotation + limb as f32 * 2.399963;
        let limb_reach = radius * (0.48 + variation * 0.23);
        let tip = lean + Vec2::new(angle.cos(), angle.sin()) * limb_reach;
        let lobe = if open_crown {
            Vec2::new(radius * (0.32 + variation * 0.17), radius * (0.30 + variation * 0.20))
        } else {
            Vec2::new(radius * (0.43 + variation * 0.24), radius * (0.40 + variation * 0.27))
        };
        reach = reach.max(tip.length() + lobe.x.max(lobe.y) * threshold_reach);
    }
    // One voxel of margin: a leaf's far edge sits up to a voxel beyond its centre,
    // and the lobe bound is per axis rather than along each tip direction.
    reach + scale
}

/// Highest leaf, metres above the tree's ground voxel, mirroring `block()`:
/// the trunk top, then each crown lobe's vertical extent at its tip. Replaces
/// the `height + canopy_height` bound, which overshoots by about a voxel.
pub(super) fn crown_top(cfg: &WorldSampleConfig, tree: &TreeProfile) -> f32 {
    if tree.form == TreeForm::Giant { return giant::bounds(cfg, tree).1; }
    if let Some((_, top)) = woodland::bounds(cfg, tree) { return top; }
    smooth_top(cfg, tree) + foliage::pad(cfg)
}

fn smooth_top(cfg: &WorldSampleConfig, tree: &TreeProfile) -> f32 {
    let scale = cfg.voxel_meters();
    let height = tree.trunk_h as f32 * scale;
    let crown_h = tree.canopy_height as f32 * scale;
    if woodland::applies(cfg, tree) { return height + crown_h + scale; }
    if let Some(top) = forms::crown_top(cfg, tree, height, crown_h) {
        return top;
    }
    if tree.conifer && tree.form == TreeForm::Classic {
        // Whorls stop at height + one voxel; leaves fill the top cell.
        return height + scale;
    }
    let open_crown = cfg.generator_version >= 11;
    let core_height = if open_crown { 0.54 } else { 0.68 };
    let threshold_reach = if open_crown { 1.07f32.sqrt() } else { 1.06f32.sqrt() };
    let crown_y = height - 0.1;
    let mut top = crown_y + crown_h * core_height * threshold_reach;
    for limb in 0..tree.branch_count {
        let variation = hash3(tree.cell_x, limb, tree.cell_z, cfg.seed.wrapping_add(12083));
        let tip_height = if open_crown {
            (variation - 0.55) * crown_h * 0.95
        } else {
            (variation - 0.20) * crown_h * 0.48
        };
        let lobe_y = if open_crown {
            crown_h * (0.31 + variation * 0.19)
        } else {
            crown_h * (0.44 + variation * 0.27)
        };
        // `block()` centres each lobe 0.12 crown heights above its tip.
        let lobe_top = crown_y + tip_height + crown_h * 0.12 + lobe_y * threshold_reach;
        top = top.max(lobe_top);
    }
    // One voxel of margin for the top face, as in `crown_reach`.
    top.min(height + crown_h) + 0.5 * scale
}
