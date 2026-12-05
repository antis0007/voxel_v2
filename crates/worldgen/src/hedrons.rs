//! Editable mana installations. No runtime stamping: ordinary saved voxel edits
//! override these samples, including Air, so mining never regrows a display mesh.
use crate::{WorldSampleConfig, WorldType};
use engine_content::{BlockId, mana_sources::TABLE};
use engine_core::hash::hash01;
use glam::{IVec3, Vec3};
use std::{cell::RefCell, collections::HashMap};

pub const RADIUS_M: f32 = 1.25;

#[derive(Clone, Copy, Debug)]
pub struct Hedron {
    pub base: IVec3,
    pub ground: i32,
    pub block: i32,
    pub row: usize,
    /// Generators before `TRUE_OCTAHEDRON_GENERATOR` seat the gem on a solid root column.
    pub root: bool,
}

impl Hedron {
    pub fn radius(vm: f32) -> f32 {
        RADIUS_M.max(vm * 1.7)
    }

    pub fn centre(self, vm: f32) -> Vec3 {
        (self.base.as_vec3() + Vec3::new(self.block as f32 * 0.5, 0.0, self.block as f32 * 0.5)) * vm
            + Vec3::Y * Self::radius(vm)
    }

    pub fn core(self, vm: f32) -> IVec3 {
        (self.centre(vm) / vm).floor().as_ivec3()
    }

    /// Signed cut sampled at voxel centres. Meshing and optical tracing use the
    /// same piecewise-linear field; removing a sample opens both representations.
    pub fn surface_distance(self, p: IVec3, vm: f32, present: bool) -> f32 {
        let point = p.as_vec3() + Vec3::splat(0.5);
        let q = (point - self.centre(vm) / vm).abs();
        let width = [0.95, 1.10, 1.0, 1.05, 1.15][self.row % 5];
        let cut = q.x.max(q.z) * (std::f32::consts::SQRT_2 / width) + q.y - Self::radius(vm) / vm;
        let root_min = self.base.as_vec3();
        let root_max = root_min + Vec3::new(self.block as f32, (self.core(vm).y - self.base.y + 1) as f32, self.block as f32);
        let field = if self.root { cut.min((root_min - point).max(point - root_max).max_element()) } else { cut };
        if self.material(p, vm) == Some(BlockId::Crystal) {
            if present { field.min(-1.0 / 1024.0) } else { field.abs().max(0.40) }
        } else { field.max(1.0 / 1024.0) }
    }

    pub fn pylons(self) -> [IVec3; 4] {
        let out = TABLE.pylon_offset * self.block;
        [(out, 0), (-out, 0), (0, out), (0, -out)]
            .map(|(x, z)| IVec3::new(self.base.x + x, self.ground, self.base.z + z))
    }

    /// Exactly the same cells are used by generation, inspection and integrity.
    pub fn material(self, p: IVec3, vm: f32) -> Option<BlockId> {
        // A narrow root seats the stepped tip even when the centre lies between
        // two fine voxels. It is real crystal, not a hovering decorative collar.
        if self.root
            && p.y >= self.base.y
            && p.y <= self.core(vm).y
            && p.x >= self.base.x
            && p.x < self.base.x + self.block
            && p.z >= self.base.z
            && p.z < self.base.z + self.block
        {
            return Some(BlockId::Crystal);
        }
        let q = (p.as_vec3() + Vec3::splat(0.5)) * vm - self.centre(vm);
        // A compact cut component with a real voxel boundary. Elements have a
        // different broad section; their sockets carry the element colour.
        let width = [0.95, 1.10, 1.0, 1.05, 1.15][self.row % 5];
        let radius = Self::radius(vm);
        if q.x.abs().max(q.z.abs()) * std::f32::consts::SQRT_2 / width + q.y.abs() <= radius {
            return Some(BlockId::Crystal);
        }
        let half = self.block as f32 * 0.5;
        let d = p.as_vec3() + Vec3::splat(0.5) - self.base.as_vec3() - Vec3::new(half, 0.0, half);
        let floor = self.ground + 1;
        let b = self.block;
        let foundation = p.y >= floor - 2 * b && p.y < floor + b && d.x.abs().max(d.z.abs()) <= 2.0 * b as f32;
        let socket = p.y >= floor + b && p.y < self.base.y && d.x.abs().max(d.z.abs()) <= b as f32;
        if foundation || socket {
            return Some(BlockId::WeatheredBricks);
        }
        // Four readable socket feet; the required pylon cells above stay empty.
        if p.y == self.ground
            && self
                .pylons()
                .iter()
                .any(|foot| p.x >= foot.x && p.x < foot.x + b && p.z >= foot.z && p.z < foot.z + b)
        {
            return Some(BlockId::WeatheredBricks);
        }
        None
    }
}

#[derive(Default)]
struct Memo {
    config: Option<WorldSampleConfig>,
    sites: HashMap<(i32, i32), Option<Hedron>>,
    columns: HashMap<(i32, i32), Option<Hedron>>,
}
thread_local! { static MEMO: RefCell<Memo> = RefCell::new(Memo::default()); }

pub fn hosts(cfg: &WorldSampleConfig) -> bool {
    cfg.generator_version >= 3
        && !matches!(
            cfg.world_type,
            WorldType::Nether | WorldType::Manyfold | WorldType::Hall | WorldType::Realm(_) | WorldType::Superflat
        )
}

fn prepare(memo: &mut Memo, cfg: &WorldSampleConfig) {
    if memo.config != Some(*cfg) {
        *memo = Memo {
            config: Some(*cfg),
            ..Default::default()
        };
    }
}

fn site_cached(memo: &mut Memo, cfg: &WorldSampleConfig, x: i32, z: i32) -> Option<Hedron> {
    if let Some(found) = memo.sites.get(&(x, z)) {
        return *found;
    }
    let word = cfg.seed ^ (x as u32).wrapping_mul(0x9e37_79b1) ^ (z as u32).wrapping_mul(0x85eb_ca77) ^ 0x4ed2_0a11;
    let found = (hash01(word) < TABLE.share)
        .then(|| crate::sites::site_seat(cfg, x, z, 0x4ed2_0a11))
        .flatten()
        .map(|(sx, sz)| {
            let vm = cfg.voxel_meters();
            let block = (0.5 / vm).ceil().max(1.0) as i32;
            let snap = |v: f32| ((v / vm).floor() as i32).div_euclid(block) * block;
            let (x, z) = (snap(sx), snap(sz));
            let ground = crate::terrain_height(cfg, x, z).max(cfg.water_level());
            let row =
                ((hash01(word ^ 0x7f4a_7c15) * TABLE.essences.len() as f32) as usize).min(TABLE.essences.len() - 1);
            Hedron {
                base: IVec3::new(x, ground + 1 + TABLE.hover * block, z),
                ground,
                block,
                row,
                root: !engine_voxel::uses_true_octahedron(cfg.generator_version),
            }
        });
    if memo.sites.len() >= 4096 {
        memo.sites.clear();
    }
    memo.sites.insert((x, z), found);
    found
}

pub fn site(cfg: &WorldSampleConfig, x: i32, z: i32) -> Option<Hedron> {
    if !hosts(cfg) {
        return None;
    }
    MEMO.with(|cell| {
        let mut memo = cell.borrow_mut();
        prepare(&mut memo, cfg);
        site_cached(&mut memo, cfg, x, z)
    })
}

pub fn column(cfg: &WorldSampleConfig, x: i32, z: i32) -> Option<Hedron> {
    if !hosts(cfg) {
        return None;
    }
    MEMO.with(|cell| {
        let mut memo = cell.borrow_mut();
        prepare(&mut memo, cfg);
        if let Some(found) = memo.columns.get(&(x, z)) {
            return *found;
        }
        let vm = cfg.voxel_meters();
        let m = (Vec3::new(x as f32, 0.0, z as f32) + Vec3::new(0.5, 0.0, 0.5)) * vm;
        let span = crate::sites::site_region_span(cfg);
        let rx = (m.x / span).round() as i32;
        let rz = (m.z / span).round() as i32;
        let mut found = None;
        'regions: for dz in -1..=1 {
            for dx in -1..=1 {
                if let Some(h) = site_cached(&mut memo, cfg, rx + dx, rz + dz) {
                    let delta = m - h.centre(vm);
                    let reach = (TABLE.pylon_offset + 1) as f32 * h.block as f32 * vm;
                    if delta.x.abs() <= reach && delta.z.abs() <= reach {
                        found = Some(h);
                        break 'regions;
                    }
                }
            }
        }
        if memo.columns.len() >= 4096 {
            memo.columns.clear();
        }
        memo.columns.insert((x, z), found);
        found
    })
}

pub fn block(cfg: &WorldSampleConfig, p: IVec3) -> Option<BlockId> {
    column(cfg, p.x, p.z)?.material(p, cfg.voxel_meters())
}
