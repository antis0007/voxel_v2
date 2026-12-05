//! Connected, terrain-following root wood. The independent seed does not
//! consume crown randomness. Plans are bounded and cached, never grown per voxel.
use super::{BlockId, IVec3, TreeForm, TreeProfile, WorldSampleConfig, hash2};
use crate::{ColumnSample, Profiles};
use glam::{Vec3, Vec3Swizzles};
use std::cell::RefCell;

const REACH: f32 = 7.0;
const DEPTH: f32 = 2.5;
const MAX_SEGMENTS: usize = 57; // taproot + seven roots, each six spans and two forks

pub(crate) fn active(cfg: &WorldSampleConfig) -> bool {
    engine_voxel::uses_rooted_vegetation(cfg.generator_version)
        && crate::features::surface(cfg).is_some()
}

pub(crate) fn soil(block: BlockId) -> bool {
    matches!(block, BlockId::Grass | BlockId::Dirt | BlockId::Mud | BlockId::Clay
        | BlockId::Sand | BlockId::FungalSoil | BlockId::GroveMoss)
}

#[derive(Clone, Copy, Default)]
struct Segment {
    a: Vec3,
    delta: Vec3,
    inverse_length: f32,
    ra: f32,
    rb: f32,
    lo: Vec3,
    hi: Vec3,
}

impl Segment {
    fn contains(self, p: Vec3) -> bool {
        if p.cmplt(self.lo).any() || p.cmpgt(self.hi).any() { return false; }
        let t = ((p - self.a).dot(self.delta) * self.inverse_length).clamp(0.0, 1.0);
        let radius = self.ra + (self.rb - self.ra) * t;
        (p - self.a - self.delta * t).length_squared() <= radius * radius
    }
}

struct Plan {
    segments: [Segment; MAX_SEGMENTS],
    count: usize,
    lo: Vec3,
    hi: Vec3,
}

impl Plan {
    fn add(&mut self, a: Vec3, b: Vec3, ra: f32, rb: f32, scale: f32) {
        if self.count == MAX_SEGMENTS { return; }
        // A bounded voxel radius keeps diagonal roots face-connected even on
        // coarse grids. On a fine grid the authored taper remains visible.
        let (ra, rb) = (ra.max(scale * 0.84), rb.max(scale * 0.84));
        let pad = Vec3::splat(ra.max(rb));
        let lo = a.min(b) - pad;
        let hi = a.max(b) + pad;
        self.segments[self.count] = Segment {
            a, delta: b - a, inverse_length: (b - a).length_squared().max(0.0001).recip(),
            ra, rb, lo, hi,
        };
        self.count += 1;
        self.lo = self.lo.min(lo);
        self.hi = self.hi.max(hi);
    }

    fn build(cfg: &WorldSampleConfig, tree: &TreeProfile) -> Self {
        let scale = cfg.voxel_meters();
        let mut out = Self { segments: [Segment::default(); MAX_SEGMENTS], count: 0,
            lo: Vec3::splat(f32::INFINITY), hi: Vec3::splat(f32::NEG_INFINITY) };
        let palm = tree.form == TreeForm::RainforestPalm;
        let radius = super::structure::root_radius(cfg, tree).unwrap_or_else(|| {
            (tree.trunk_h as f32 * scale * 0.025).clamp(0.24, 2.0)
        }).clamp(0.20, 2.2);
        let start = Vec3::Y * (scale + radius * 0.25);
        out.add(start, -Vec3::Y * (0.8 + radius * 0.55), radius * 0.8, radius * 0.25, scale);
        let random = |salt| hash2(tree.cell_x, tree.cell_z, cfg.seed.wrapping_add(salt));
        let count = if palm { 7 } else { 4 + (random(402_001) * 3.0) as usize };
        let rotation = random(402_003) * std::f32::consts::TAU;
        let ground = |offset: Vec3| {
            let x = tree.anchor_x + (offset.x / scale).round() as i32;
            let z = tree.anchor_z + (offset.z / scale).round() as i32;
            (crate::sample_column(cfg, x, z).height - tree.ground_y) as f32 * scale
        };
        for root in 0..count {
            let salt = 402_101 + root as u32 * 17;
            let angle = rotation + root as f32 * std::f32::consts::TAU / count as f32
                + (random(salt) - 0.5) * 0.35;
            let dir = Vec3::new(angle.cos(), 0.0, angle.sin());
            let side = Vec3::Y.cross(dir);
            let length = (1.1 + radius * if palm { 2.2 } else { 3.4 })
                .min(REACH - 1.2) * (0.76 + random(salt + 1) * 0.24);
            let width = radius * if palm { 0.22 } else { 0.48 };
            let bend = (random(salt + 2) - 0.5) * length * 0.28;
            let mut previous = start;
            let mut previous_width = width;
            let mut fork = start;
            let mut fork_width = width;
            for node in 1..=6 {
                let t = node as f32 / 6.0;
                let offset = dir * length * t + side * bend * t * t;
                let floor = ground(offset);
                // Stop at cliffs; never stretch a floating bridge across a
                // ravine or search a remote soil column for a root tip.
                if floor.abs() > 3.5 || (floor - previous.y).abs() > 2.1 + scale { break; }
                // A visible shoulder leaves the bole before the taper enters soil.
                // The voxel term keeps small-tree roots above the ground cap.
                let exposure = (radius * 0.55 + scale) * (1.0 - t).powi(2) - 0.02 - t * 0.45;
                let end = offset + Vec3::Y * (floor + exposure);
                let next_width = width * (1.0 - t * 0.90);
                out.add(previous, end, previous_width, next_width, scale);
                previous = end;
                previous_width = next_width;
                if node == 4 { fork = end; fork_width = next_width; }
            }
            if fork == start { continue; }
            for direction in [-1.0, 1.0] {
                let offset = fork * Vec3::new(1.0, 0.0, 1.0)
                    + (dir * 0.65 + side * direction * 0.65) * length * 0.25;
                let floor = ground(offset);
                if floor.abs() > 3.5 || (floor - fork.y).abs() > 2.1 + scale { continue; }
                out.add(fork, offset + Vec3::Y * (floor - 0.85), fork_width,
                    width * 0.06, scale);
            }
        }
        out
    }
}

type Key = (WorldSampleConfig, i32, i32, i32, i32, i32, TreeForm);
type Slot = Option<(Key, Plan)>;
thread_local! {
    static PLANS: RefCell<Vec<Slot>> = RefCell::new((0..64).map(|_| None).collect());
}

pub(crate) fn tree(cfg: &WorldSampleConfig, tree: &TreeProfile, p: IVec3) -> bool {
    if !active(cfg) || tree.form == TreeForm::Fungal { return false; }
    let q = (p - IVec3::new(tree.anchor_x, tree.ground_y, tree.anchor_z)).as_vec3() * cfg.voxel_meters();
    if q.xz().abs().max_element() > REACH || q.y.abs() > 6.5 { return false; }
    let key = (*cfg, tree.cell_x, tree.cell_z, tree.ground_y, tree.trunk_h, tree.canopy_radius, tree.form);
    let slot = (tree.cell_x.rem_euclid(8) + tree.cell_z.rem_euclid(8) * 8) as usize;
    PLANS.with(|cache| {
        let mut cache = cache.borrow_mut();
        if !matches!(&cache[slot], Some((saved, _)) if *saved == key) {
            cache[slot] = Some((key, Plan::build(cfg, tree)));
        }
        let Some((_, plan)) = cache[slot].as_ref() else {
            return false;
        };
        !q.cmplt(plan.lo).any() && !q.cmpgt(plan.hi).any()
            && plan.segments[..plan.count].iter().any(|segment| segment.contains(q))
    })
}

/// Soil-only insertion after caves and authored structures have had priority.
pub(crate) fn buried(cfg: &WorldSampleConfig, p: IVec3, column: ColumnSample,
    material: BlockId, profiles: &impl Profiles) -> BlockId
{
    if !active(cfg) || !soil(material) || !soil(column.surface)
        || p.y > column.height || column.height - p.y > cfg.blocks_for_span(DEPTH)
    { return material; }
    let cell = cfg.blocks_for_span(12.0);
    let (cx, cz) = (p.x.div_euclid(cell), p.z.div_euclid(cell));
    // Seven metre reach fits the current and eight neighbouring placement cells.
    for z in cz - 1..=cz + 1 {
        for x in cx - 1..=cx + 1 {
            if let Some(profile) = profiles.tree(cfg, x, z)
                && tree(cfg, &profile, p)
            { return BlockId::Log; }
        }
    }
    material
}
