//! Generator 137 broadleaf woodland: a branching skeleton whose foliage is a
//! set of clusters hung from twig tips, not a crown envelope. Primary limbs
//! leave one open sector, secondaries fork off along each limb, and every
//! cluster is an oriented mass with a protruding and a hanging lobe whose
//! underside sags by its own density. Geometry is metres from the anchor;
//! the grid only decides how much of it a voxel can show.
use super::foliage::{self, Relief};
use super::{BlockId, IVec3, TreeProfile, WorldSampleConfig, distance_to_segment, woodland};
use crate::value_noise3;
use glam::{Vec2, Vec3, Vec3Swizzles};
use std::cell::RefCell;

mod grow;
#[cfg(test)]
mod tests;

/// Original authoring gate; also released in tree-only generator 127.
pub const VERSION: u32 = 137;

pub(super) const MAX_SEGMENTS: usize = 128;
pub(super) const MAX_CLUSTERS: usize = 192;
pub(super) const MAX_GROUPS: usize = 8;
/// Wood radius floor in voxels; a capsule this thick is 6-connected.
const MIN_WOOD_VOXELS: f32 = 0.84;
/// Smallest leaf mass radius in voxels on any grid.
const MIN_LEAF_VOXELS: f32 = 0.9;
/// Leaves fill `field < 0.84 + edge * 0.22`; lobes end at sqrt(1.06).
const LEAF_REACH: f32 = 1.029_563;
/// Wavelength of the underside sag noise, metres.
const SAG_WAVELENGTH: f32 = 1.3;

#[derive(Clone, Copy, Default)]
pub(super) struct Segment {
    pub a: Vec3,
    pub b: Vec3,
    pub ra: f32,
    pub rb: f32,
    pub y_min: f32,
    pub y_max: f32,
    pub twig: bool,
}

/// One foliage mass: an ellipsoid stretched along `axis` (the twig that
/// carries it). `density` in 0.6..1 sets how far the underside sags.
#[derive(Clone, Copy, Default)]
pub(super) struct Cluster {
    pub c: Vec3,
    pub axis: Vec3,
    pub side: Vec3,
    pub up: Vec3,
    /// Radii along the axis, up and sideways.
    pub r: Vec3,
    pub density: f32,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Group {
    pub lo: Vec3,
    pub hi: Vec3,
    pub wood_lo: Vec3,
    pub wood_hi: Vec3,
    pub segments: (u8, u8),
    pub clusters: (u8, u8),
}

#[derive(Clone, Copy)]
struct Vine {
    top: IVec3,
    bottom_y: i32,
    block: BlockId,
    /// Gate 703 curtain: columns `first..first + 8` along `across` that hang,
    /// one bit each, with the cells each column's hem stops short. A plain
    /// vine is the single column at offset 0 (`first` 0, `columns` 1).
    across: IVec3,
    first: i8,
    columns: u8,
    hems: [u8; 8],
}

#[derive(Clone, Copy)]
pub(super) struct Buttress {
    pub axis: Vec2,
    pub length: f32,
    pub height: f32,
    pub width: f32,
}

impl Buttress {
    fn contains(&self, q: Vec3, scale: f32) -> bool {
        let p = q.xz();
        let t = p.dot(self.axis) / self.length;
        if !(0.0..1.0).contains(&t) {
            return false;
        }
        let remaining = 1.0 - t;
        let top = self.height * remaining * (0.55 + 0.45 * remaining);
        let width = (self.width * remaining).max(scale * 0.72);
        q.y <= top && p.perp_dot(self.axis).abs() <= width
    }
}

#[derive(Clone, Copy)]
pub(super) struct Structure {
    pub segments: [Segment; MAX_SEGMENTS],
    pub segment_count: usize,
    pub clusters: [Cluster; MAX_CLUSTERS],
    pub cluster_count: usize,
    pub groups: [Group; MAX_GROUPS],
    pub group_count: usize,
    pub flare: f32,
    pub flare_h: f32,
    pub wood_floor: f32,
    pub relief: Option<Relief>,
    pub sag_seed: u32,
    pub detailed_lobes: bool,
    pub faceted_lobes: bool,
    pub palm_fronds: bool,
    pub palm_blades: bool,
    pub leafless: bool,
    /// Gate 716: three coconut clusters hung under the crownshaft (metres, radius).
    pub coconuts: Option<([Vec3; 3], f32)>,
    pub buttresses: [Option<Buttress>; 5],
    vines: [Option<Vine>; 6],
    vine_draw: Option<grow::Draw>,
}

pub(super) enum Hit {
    Wood,
    Leaf,
    Air,
}

/// One interval of a palm midrib in world metres.
#[derive(Clone, Copy)]
pub struct PalmSegment {
    pub start: Vec3,
    pub end: Vec3,
    pub width: f32,
    pub index: usize,
}

pub(crate) fn palm_segments(cfg: &WorldSampleConfig, t: &TreeProfile) -> Vec<PalmSegment> {
    if t.form != super::TreeForm::RainforestPalm
        || cfg.generator_version < engine_voxel::PALM_SPECIES_GENERATOR {
        return Vec::new();
    }
    let origin = (IVec3::new(t.anchor_x, t.ground_y, t.anchor_z).as_vec3() + 0.5)
        * cfg.voxel_meters();
    with(cfg, t, |s, _| {
        s.groups[1..s.group_count].iter().flat_map(|g| {
            s.clusters[g.clusters.0 as usize..g.clusters.1 as usize].iter().enumerate()
                .map(|(index, l)| PalmSegment {
                    start: origin + l.c - l.axis * l.r.x,
                    end: origin + l.c + l.axis * l.r.x,
                    width: l.r.z,
                    index,
                })
        }).collect()
    })
}

/// One crown mass for the far proxy: an axis-aligned ellipsoid in metres
/// relative to the tree's ground voxel.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Lobe {
    pub centre: Vec3,
    pub radii: Vec3,
}

pub(crate) fn applies(cfg: &WorldSampleConfig, t: &TreeProfile) -> bool {
    t.form.is_rainforest() || t.form == super::TreeForm::OldOak || grow::uses_anatomy(cfg, t)
        || ((cfg.generator_version == engine_voxel::TREE_DETAIL_GENERATOR || cfg.generator_version >= VERSION)
            && woodland::applies(cfg, t))
}

impl Structure {
    pub(super) fn empty() -> Self {
        Self {
            segments: [Segment::default(); MAX_SEGMENTS],
            segment_count: 0,
            clusters: [Cluster::default(); MAX_CLUSTERS],
            cluster_count: 0,
            groups: [Group::default(); MAX_GROUPS],
            group_count: 0,
            flare: 0.0,
            flare_h: 1.0,
            wood_floor: MIN_WOOD_VOXELS,
            relief: None,
            sag_seed: 0,
            detailed_lobes: false,
            faceted_lobes: false,
            palm_fronds: false,
            palm_blades: false,
            leafless: false,
            coconuts: None,
            buttresses: [None; 5],
            vines: [None; 6],
            vine_draw: None,
        }
    }

    fn outset(&self) -> f32 {
        if self.relief.is_some() { foliage::OUTSET } else { 0.0 }
    }

    fn clusters(&self) -> &[Cluster] {
        &self.clusters[..self.cluster_count]
    }

    fn cluster_extent(&self, l: &Cluster) -> Vec3 {
        if self.palm_fronds {
            l.axis.abs() * l.r.x + l.side.abs() * l.r.z + Vec3::splat(l.r.y)
        } else {
            Vec3::splat(l.r.max_element() * LEAF_REACH + self.outset())
        }
    }

    /// Outermost leaf, metres from the anchor axis.
    pub fn reach(&self) -> f32 {
        let leaves = self.clusters().iter().map(|l| {
            let extent = self.cluster_extent(l);
            l.c.xz().length() + if self.palm_fronds { extent.xz().length() } else { extent.x }
        });
        let wood = self.segments[..self.segment_count]
            .iter()
            .map(|s| (s.a.xz().length() + s.ra).max(s.b.xz().length() + s.rb));
        let roots = self.buttresses.iter().flatten().map(|root| root.length.hypot(root.width));
        leaves.chain(wood).chain(roots).fold(0.0, f32::max)
    }

    /// Highest leaf, metres above the anchor's ground voxel.
    pub fn top(&self) -> f32 {
        if self.leafless {
            return self.wood_top();
        }
        self.clusters().iter().map(|l| l.c.y + self.cluster_extent(l).y).fold(0.0, f32::max)
    }

    fn wood_top(&self) -> f32 {
        self.segments[..self.segment_count].iter().map(|s| {
            (s.a.y + s.ra).max(s.b.y + s.rb)
        }).fold(0.0, f32::max)
    }

    /// Squared normalised distance from `q` to this cluster and its smallest
    /// radius. The lower half sags by density and a slow noise, so no two
    /// undersides share one curve.
    fn field(&self, l: &Cluster, q: Vec3, scale: f32, best: f32, sag: &mut Option<f32>) -> (f32, f32) {
        let d = q - l.c;
        if self.palm_fronds {
            // Consecutive pieces share a spine endpoint. Cover every voxel the
            // spine crosses, including all cells incident to an edge or corner.
            let along = d.dot(l.axis);
            if self.palm_blades {
                // Cover the connected ribbon, including every cell its edge
                // crosses. From any covered cell, steps toward the nearest
                // point on the ribbon only reduce the distance to it.
                let beyond = (along.abs() - l.r.x).max(0.0);
                let across = (d.dot(l.side).abs() - l.r.z).max(0.0);
                let up = d.dot(l.up);
                let distance = beyond * beyond + across * across + up * up;
                return (if distance <= 0.75 * scale * scale { 0.0 } else { f32::MAX }, scale);
            }
            let offset = d - l.axis * along.clamp(-l.r.x, l.r.x);
            if offset.length_squared() <= 0.75 * scale * scale {
                return (0.0, scale);
            }
            let across = offset.dot(l.side) / l.r.z;
            let vertical = offset.dot(l.up) / l.r.y;
            let beyond = (along.abs() - l.r.x).max(0.0) / l.r.y;
            return (across * across + vertical * vertical + beyond * beyond, l.r.y);
        }
        // Coarse grids widen small masses to a voxel, as the wood floor does,
        // so a twig's leaves never vanish into one empty cell.
        let r = l.r.max(Vec3::splat(scale * MIN_LEAF_VOXELS));
        let (a, u, s) = (d.dot(l.axis), d.dot(l.up), d.dot(l.side));
        let along = (a / r.x).powi(2);
        let across = (s / r.z).powi(2);
        let mut ry = r.y;
        if u < 0.0 {
            // Even the widest possible underside cannot beat the current
            // nearest mass. Skip its three-dimensional noise lookup.
            if along + (u / (ry * 1.16)).powi(2) + across >= best {
                return (f32::MAX, 1.0);
            }
            let n = *sag.get_or_insert_with(|| {
                value_noise3(q.x / SAG_WAVELENGTH, q.y / SAG_WAVELENGTH, q.z / SAG_WAVELENGTH, self.sag_seed)
            });
            ry *= (0.50 + 0.50 * l.density) * (0.70 + 0.45 * n);
        }
        let f = if self.faceted_lobes {
            foliage::faceted_field(Vec3::new(a / r.x, u / ry, s / r.z))
        } else { along + (u / ry).powi(2) + across };
        (f, r.x.min(ry).min(r.z))
    }

    /// Classifies one voxel centre `q` (metres from the anchor ground voxel).
    pub fn sample(&self, q: Vec3, scale: f32, edge: f32) -> Hit {
        if q.y <= self.flare_h && self.buttresses.iter().flatten().any(|root| root.contains(q, scale)) {
            return Hit::Wood;
        }
        let floor = scale * self.wood_floor;
        let (mut field, mut size) = (f32::MAX, 1.0);
        let mut sag = None;
        for (index, g) in self.groups[..self.group_count].iter().enumerate() {
            if q.cmplt(g.lo).any() || q.cmpgt(g.hi).any() {
                continue;
            }
            if q.cmpge(g.wood_lo).all() && q.cmple(g.wood_hi).all() {
                for (i, s) in self.segments[g.segments.0 as usize..g.segments.1 as usize].iter().enumerate() {
                    if q.y < s.y_min || q.y > s.y_max {
                        continue;
                    }
                    let (d, t) = distance_to_segment(q, s.a, s.b);
                    let mut r = s.ra + (s.rb - s.ra) * t;
                    if index == 0 && i == 0 {
                        let k = (1.0 - q.y / self.flare_h).max(0.0);
                        r += s.ra * self.flare * k * k;
                    }
                    let hit = if s.twig {
                        d <= r || (d * d <= 0.7501 * scale * scale && twig_crosses_cell(q, scale, s))
                    } else {
                        d <= r.max(floor)
                    };
                    if hit {
                        return Hit::Wood;
                    }
                }
            }
            for l in &self.clusters[g.clusters.0 as usize..g.clusters.1 as usize] {
                let (f, s) = self.field(l, q, scale, field, &mut sag);
                if f < field {
                    field = f;
                    size = s;
                }
            }
        }
        if field == f32::MAX {
            return Hit::Air;
        }
        let leaf = match self.relief {
            Some(relief) => relief.leaf(q, scale, field, size, foliage::CLUSTER),
            None => field < 0.84 + edge * 0.22,
        };
        if leaf { Hit::Leaf } else { Hit::Air }
    }

    /// One bounding ellipsoid per limb group, for the far proxy.
    pub fn lobes(&self) -> ([Lobe; MAX_GROUPS], usize) {
        let mut out = [Lobe::default(); MAX_GROUPS];
        let mut n = 0;
        for g in &self.groups[..self.group_count] {
            let clusters = &self.clusters[g.clusters.0 as usize..g.clusters.1 as usize];
            if clusters.is_empty() {
                continue;
            }
            let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
            for l in clusters {
                let r = if self.palm_fronds {
                    self.cluster_extent(l)
                } else if self.detailed_lobes {
                    let along = l.axis * l.r.x;
                    let up = l.side.cross(l.axis) * l.r.y;
                    let across = l.side * l.r.z;
                    let extent = along * along + up * up + across * across;
                    Vec3::new(extent.x.sqrt(), extent.y.sqrt(), extent.z.sqrt())
                } else {
                    Vec3::splat(l.r.max_element())
                };
                lo = lo.min(l.c - r);
                hi = hi.max(l.c + r);
            }
            out[n] = Lobe { centre: (lo + hi) * 0.5, radii: (hi - lo) * 0.5 };
            n += 1;
        }
        (out, n)
    }

    fn vine(&self, local: IVec3) -> BlockId {
        self.vines.iter().flatten().find(|vine| {
            let d = local - vine.top;
            let along = d.x * vine.across.x + d.z * vine.across.z;
            // The cell lies on the curtain's line: no offset off the `across` axis.
            if d.x != along * vine.across.x || d.z != along * vine.across.z {
                return false;
            }
            let column = along - vine.first as i32;
            (0..8).contains(&column)
                && vine.columns >> column & 1 == 1
                && (vine.bottom_y + vine.hems[column as usize] as i32..=vine.top.y).contains(&local.y)
        }).map_or(BlockId::Air, |vine| vine.block)
    }
}

/// Intersect a thin twig with the closed voxel box. Edge- and corner-touching
/// cells keep the tip face-connected when its radius is smaller than a voxel.
fn twig_crosses_cell(q: Vec3, scale: f32, segment: &Segment) -> bool {
    let half = scale * 0.5 + 1e-6;
    let start = segment.a - q;
    let delta = segment.b - segment.a;
    let (mut enter, mut exit) = (0.0f32, 1.0f32);
    for axis in 0..3 {
        let d = delta[axis];
        if d.abs() < 1e-6 {
            if start[axis].abs() > half { return false; }
            continue;
        }
        let a = (-half - start[axis]) / d;
        let b = (half - start[axis]) / d;
        enter = enter.max(a.min(b));
        exit = exit.min(a.max(b));
        if enter > exit { return false; }
    }
    true
}

type CacheKey = (WorldSampleConfig, i32, i32, i32, i32, i32, i32, i32, super::TreeForm);
type Slot = Option<(CacheKey, Box<Structure>, (f32, f32))>;

thread_local! {
    static CACHE: RefCell<Vec<Slot>> = RefCell::new((0..64).map(|_| None).collect());
}

fn with<R>(cfg: &WorldSampleConfig, t: &TreeProfile, f: impl FnOnce(&mut Structure, (f32, f32)) -> R) -> R {
    // Long lianas are cut to the terrain below, which may differ from the
    // approximate root altitude used by a distant foliage profile.
    let ground = if super::rainforest::forest_floor(cfg) && t.form.is_rainforest() { t.ground_y } else { 0 };
    let key = (*cfg, t.cell_x, t.cell_z, ground, t.trunk_h, t.canopy_radius, t.canopy_height,
        t.branch_start_y - t.ground_y, t.form);
    let slot = (t.cell_x.rem_euclid(8) + t.cell_z.rem_euclid(8) * 8) as usize;
    CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let entry = &mut cache[slot];
        if !matches!(entry, Some((k, _, _)) if *k == key) {
            let structure = Box::new(grow::build(cfg, t));
            let scale = cfg.voxel_meters();
            let top_padding = if structure.palm_fronds { scale } else { 0.5 * scale };
            let mut top = structure.top() + top_padding;
            if cfg.generator_version >= engine_voxel::FINE_TREE_BRANCHES_GENERATOR {
                top = top.max(structure.wood_top() + scale);
            }
            let bounds = (structure.reach() + scale, top);
            *entry = Some((key, structure, bounds));
        }
        let (_, structure, bounds) = entry.as_mut().unwrap();
        f(structure, *bounds)
    })
}

/// Leaf reach and top in metres, from the same structure `block` samples.
pub(super) fn bounds(cfg: &WorldSampleConfig, t: &TreeProfile) -> (f32, f32) {
    with(cfg, t, |_, bounds| bounds)
}

/// Width of the authored bole; roots use a separate random stream.
pub(super) fn root_radius(cfg: &WorldSampleConfig, tree: &TreeProfile) -> Option<f32> {
    if !applies(cfg, tree) { return None; }
    with(cfg, tree, |structure, _| {
        structure.segments[..structure.segment_count].first().map(|segment| segment.ra)
    })
}

/// Crown masses for the far proxy, metres relative to the ground voxel.
pub(crate) fn visual(cfg: &WorldSampleConfig, t: &TreeProfile) -> ((f32, f32), [Lobe; MAX_GROUPS], usize, bool) {
    with(cfg, t, |s, bounds| {
        let (lobes, count) = s.lobes();
        (bounds, lobes, count, s.leafless)
    })
}

pub(crate) fn branches(cfg: &WorldSampleConfig, t: &TreeProfile, bare_only: bool) -> Vec<crate::TreeBranch> {
    if !applies(cfg, t) || t.form == super::TreeForm::RainforestPalm { return Vec::new(); }
    with(cfg, t, |s, _| {
        if bare_only && !s.leafless { return Vec::new(); }
        s.segments[..s.segment_count].iter().map(|s| crate::TreeBranch {
            start: s.a, end: s.b, start_radius: s.ra, end_radius: s.rb,
        }).collect()
    })
}

pub(crate) fn leaf_clusters(cfg: &WorldSampleConfig, t: &TreeProfile) -> Vec<crate::TreeLeafCluster> {
    if !applies(cfg, t) || t.form == super::TreeForm::RainforestPalm { return Vec::new(); }
    let scale = cfg.voxel_meters();
    with(cfg, t, |s, _| {
        s.clusters().iter().map(|cluster| crate::TreeLeafCluster {
            centre: cluster.c, axis: cluster.axis, side: cluster.side, up: cluster.up,
            radii: cluster.r.max(Vec3::splat(scale * MIN_LEAF_VOXELS)),
        }).collect()
    })
}

pub(super) fn block(cfg: &WorldSampleConfig, t: &TreeProfile, p: IVec3) -> BlockId {
    let scale = cfg.voxel_meters();
    let local = p - IVec3::new(t.anchor_x, t.ground_y, t.anchor_z);
    let q = local.as_vec3() * scale;
    if q.y <= 0.0 {
        return BlockId::Air;
    }
    with(cfg, t, |s, (reach, top)| {
        if q.y > top || q.xz().length_squared() > reach * reach {
            return BlockId::Air;
        }
        let edge = if s.relief.is_none() && !s.palm_fronds { super::skeleton::edge(cfg, p, 137_121) } else { 0.5 };
        match s.sample(q, scale, edge) {
            Hit::Wood => BlockId::Log,
            Hit::Leaf if s.palm_fronds => BlockId::PalmLeaves,
            Hit::Leaf if t.conifer => BlockId::PineLeaves,
            Hit::Leaf => BlockId::Leaves,
            Hit::Air if s.coconuts.is_some_and(|(c, r)| c.iter().any(|c| c.distance_squared(q) <= r * r)) => {
                BlockId::Coconut
            }
            Hit::Air => {
                if let Some(mut draw) = s.vine_draw.take() {
                    grow::hang_vines(s, cfg, t, &mut draw);
                }
                s.vine(local)
            }
        }
    })
}
