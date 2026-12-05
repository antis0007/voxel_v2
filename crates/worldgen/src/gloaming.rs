//! The Gloaming: a forest of giant trees under a sky stuck at dusk. Rolling
//! moss floor, still dark pools in the hollows, flared-root trunks with
//! layered canopies, some hollow at the base, and glowcap clusters that are
//! the forest's own light. Everything is in world metres.
//!
//! No historical world is a Gloaming realm, so this first layout needs no
//! generator gate. Any later change to it must gate on `generator_version`.
use crate::{BlockId, ColumnSample, WorldSampleConfig, hash3, value_noise2};
use glam::{IVec3, Vec2, Vec3};
use std::{cell::RefCell, collections::HashMap};

/// Pools fill hollows below this height.
pub const POOL_M: f32 = 22.0;
/// Giant tree cell edge.
const TREE_CELL_M: f32 = 22.0;
/// No trunk stands within this of the origin: the arrival clearing.
const CLEARING_M: f32 = 14.0;

const GROUND: u32 = 0x474c_4f41;
const TREE: u32 = 0x4749_414e;
const CAP: u32 = 0x4341_5053;
const SHRINE: Vec2 = Vec2::new(5.0, -25.0);
const SHRINE_POOL_RADIUS_M: f32 = 7.4;
const SHRINE_POOL_LEVEL_M: f32 = 27.0;

/// Centre at the water surface and radius of the flooded court, in metres.
pub fn shrine_pool(generator_version: u32) -> Option<(Vec3, f32)> {
    (engine_voxel::is_realm_landmark_generator(generator_version)).then_some((
        Vec3::new(SHRINE.x, SHRINE_POOL_LEVEL_M, SHRINE.y),
        SHRINE_POOL_RADIUS_M,
    ))
}

fn landmark_layout(cfg: &WorldSampleConfig) -> bool {
    engine_voxel::is_realm_landmark_generator(cfg.generator_version)
}

/// Forest floor height in metres.
pub fn ground(seed: u32, x: f32, z: f32) -> f32 {
    let base = 30.0
        + 10.0 * (value_noise2(x / 120.0, z / 120.0, seed ^ GROUND) - 0.5) * 2.0
        + 4.0 * (value_noise2(x / 30.0, z / 30.0, seed ^ GROUND.rotate_left(5)) - 0.5) * 2.0
        + 1.2 * value_noise2(x / 7.0, z / 7.0, seed ^ GROUND.rotate_left(11));
    // The clearing is flattened towards a gentle rise.
    let c = (Vec2::new(x, z).length() / CLEARING_M).min(1.0);
    let flat = 31.0;
    flat + (base - flat) * (c * c * (3.0 - 2.0 * c))
}

fn forest_region(seed: u32, flat: Vec2) -> f32 {
    value_noise2(flat.x / 86.0, flat.y / 86.0, seed ^ TREE.rotate_left(7))
}

/// Ecological regions follow the same fields as the forest floor and shrine.
pub fn biome(cfg: &WorldSampleConfig, x: f32, z: f32) -> crate::landscape::Biome {
    use crate::landscape::Biome;
    let flat = Vec2::new(x, z);
    let varied = landmark_layout(cfg);
    if varied && flat.distance_squared(SHRINE) < 13.0_f32.powi(2) {
        return Biome::OvergrownGardens;
    }
    let (ground, region) = forest_ground(cfg.seed, flat, varied, cfg.generator_version);
    if ground < POOL_M + 2.4 || (varied && region < 0.43) {
        Biome::Marsh
    } else if region > 0.68 {
        Biome::FungalGrove
    } else {
        Biome::RedwoodGrove
    }
}

fn forest_ground(seed: u32, flat: Vec2, varied: bool, version: u32) -> (f32, f32) {
    let height = ground(seed, flat.x, flat.y);
    if !varied {
        return (height, 0.5);
    }
    let region = forest_region(seed, flat);
    let slope = ((flat.length() - 15.0) / 15.0).clamp(0.0, 1.0);
    let channels = ((0.43 - region) * 17.0).clamp(0.0, 6.0);
    let crest = ((region - 0.52) * 24.0).clamp(0.0, 8.0);
    let stone = value_noise2(flat.x / 11.0, flat.y / 11.0, seed ^ GROUND.rotate_left(17));
    let landform = if matches!(version, engine_voxel::REALM_ECOLOGY_GENERATOR | engine_voxel::REALM_ARCHIPELAGO_GENERATOR | engine_voxel::ROMANTIC_REALMS_GENERATOR) {
        // Connected low ground and rock shoulders, with the arrival/shrine
        // kept on their established terrain rather than scattered noise pits.
        let bend = value_noise2(flat.x / 65.0, flat.y / 65.0, seed ^ CAP);
        let channel = (1.0 - ((region - 0.43) / 0.085).abs()).max(0.0);
        let shoulder = ((stone - 0.54) * 8.0).max(0.0);
        let shrine_clear = ((flat.distance(SHRINE) - 14.0) / 12.0).clamp(0.0, 1.0);
        (shoulder - channel * (2.0 + bend * 3.0)) * shrine_clear
    } else { 0.0 };
    (height + slope * (crest * (0.35 + stone) - channels + landform), region)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Giant {
    pub trunk: Vec2,
    pub base: f32,
    pub radius: f32,
    pub height: f32,
    pub hollow: bool,
}

/// The giant of a tree cell, if one grows there.
pub fn giant(seed: u32, cell: (i32, i32)) -> Option<Giant> {
    let j = |k: i32| hash3(cell.0, k, cell.1, seed ^ TREE);
    if j(0) < 0.3 {
        return None;
    }
    let trunk = Vec2::new(
        (cell.0 as f32 + 0.2 + 0.6 * j(1)) * TREE_CELL_M,
        (cell.1 as f32 + 0.2 + 0.6 * j(2)) * TREE_CELL_M,
    );
    if trunk.length() < CLEARING_M + 4.0 {
        return None;
    }
    let base = ground(seed, trunk.x, trunk.y);
    if base < POOL_M + 0.5 {
        return None;
    }
    Some(Giant {
        trunk,
        base,
        radius: 1.6 + 1.6 * j(3),
        height: 34.0 + 24.0 * j(4),
        hollow: j(5) > 0.72,
    })
}

fn place_grove_tree(cfg: &WorldSampleConfig, cell: (i32, i32)) -> Option<Giant> {
    let mut tree = giant(cfg.seed, cell)?;
    if landmark_layout(cfg) {
        if tree.trunk.distance_squared(SHRINE) < 17.0_f32.powi(2) {
            return None;
        }
        let (base, grove) = forest_ground(cfg.seed, tree.trunk, true, cfg.generator_version);
        if base < POOL_M + 0.5 {
            return None;
        }
        tree.base = base;
        if grove < 0.34 {
            // Broken canopy along the wet glades.
            if hash3(cell.0, 10, cell.1, cfg.seed ^ TREE) < 0.48 {
                return None;
            }
            tree.height *= 0.58;
            tree.radius *= 0.77;
        } else if grove > 0.59 {
            tree.height *= 1.15;
            tree.hollow = true;
        }
    }
    Some(tree)
}

#[derive(Clone, Copy)]
struct Crown {
    centre: Vec3,
    inverse_extent: Vec3,
}

#[derive(Clone, Copy)]
struct PreparedGiant {
    tree: Giant,
    crowns: [Crown; 3],
    crown_shape: Vec3,
    branches: [Vec2; 4],
}

impl PreparedGiant {
    fn new(cfg: &WorldSampleConfig, tree: Giant) -> Self {
        let seed = cfg.seed ^ TREE;
        let trunk_x = seed ^ tree.trunk.x.to_bits();
        let trunk_z = seed ^ tree.trunk.y.to_bits();
        let crowns = std::array::from_fn(|k| {
            let k = k as i32;
            let (rise, width) = canopy_shape(tree.height, k);
            let centre = Vec3::new(tree.trunk.x, tree.base + rise, tree.trunk.y)
                + Vec3::new(
                    (hash3(k, 7, 0, trunk_x) - 0.5) * 6.0,
                    0.0,
                    (hash3(k, 8, 0, trunk_z) - 0.5) * 6.0,
                );
            Crown {
                centre,
                inverse_extent: Vec3::new(1.0 / width, 1.0 / (width * 0.38), 1.0 / width),
            }
        });
        let crown_shape = if matches!(cfg.generator_version, engine_voxel::REALM_ECOLOGY_GENERATOR | engine_voxel::REALM_ARCHIPELAGO_GENERATOR | engine_voxel::ROMANTIC_REALMS_GENERATOR) {
            // Individual crown proportions preserve the giant canopy density
            // while breaking the repeated stack of identical discs.
            let shape = hash3(0, 31, 0, trunk_x ^ trunk_z);
            Vec3::new(1.0 + shape * 0.16, 1.0 + shape * 0.30, 1.16 - shape * 0.16)
        } else if landmark_layout(cfg) && tree.hollow {
            Vec3::new(1.0, 1.18, 1.22)
        } else {
            Vec3::ONE
        };
        let branches = std::array::from_fn(|k| {
            let a = k as f32 * std::f32::consts::FRAC_PI_2 + hash3(k as i32, 9, 0, trunk_x) * 1.2;
            Vec2::new(a.cos(), a.sin())
        });
        Self {
            tree,
            crowns,
            crown_shape,
            branches,
        }
    }
}

#[derive(Clone, Copy)]
struct ColumnCrown {
    centre_y: f32,
    shape_y: f32,
    inverse_y: f32,
    x: f32,
    z: f32,
}

#[derive(Clone, Copy)]
struct ColumnTree {
    tree: Giant,
    distance: f32,
    crowns: [Option<ColumnCrown>; 3],
    branch_rises: [Option<f32>; 4],
}

impl ColumnTree {
    fn new(giant: &PreparedGiant, flat: Vec2) -> Option<Self> {
        let tree = giant.tree;
        let distance = flat.distance(tree.trunk);
        let crowns = giant.crowns.map(|crown| {
            let x = (flat.x - crown.centre.x) * giant.crown_shape.x * crown.inverse_extent.x;
            let z = (flat.y - crown.centre.z) * giant.crown_shape.z * crown.inverse_extent.z;
            // Leave headroom for the addition order used by Vec3::length_squared.
            (x * x + z * z <= 1.000001).then_some(ColumnCrown {
                centre_y: crown.centre.y,
                shape_y: giant.crown_shape.y,
                inverse_y: crown.inverse_extent.y,
                x,
                z,
            })
        });
        let delta = flat - tree.trunk;
        let branch_rises = giant.branches.map(|dir| {
            let along = delta.dot(dir);
            let off = (delta - dir * along).length();
            (along > 0.0 && along < tree.height * 0.3 && off < 0.9)
                .then_some(tree.height * 0.45 + along * 0.5)
        });
        let trunk_reach = (tree.radius * 2.6 + 4.5).max(tree.radius * 3.6);
        if distance > trunk_reach
            && crowns.iter().all(Option::is_none)
            && branch_rises.iter().all(Option::is_none)
        {
            return None;
        }
        Some(Self {
            tree,
            distance,
            crowns,
            branch_rises,
        })
    }
}

type TreeCell = (i32, i32);

#[derive(Default)]
struct TreePlacements {
    identity: Option<(u32, u32)>,
    trees: HashMap<TreeCell, Option<PreparedGiant>>,
    neighbourhood: Option<(TreeCell, [Option<PreparedGiant>; 25])>,
}

impl TreePlacements {
    fn refresh(&mut self, cfg: &WorldSampleConfig) {
        let identity = Some((cfg.seed, cfg.generator_version));
        if self.identity != identity || self.trees.len() >= 4096 {
            self.identity = identity;
            self.trees.clear();
            self.neighbourhood = None;
        }
    }

    fn tree(&mut self, cfg: &WorldSampleConfig, cell: TreeCell) -> Option<PreparedGiant> {
        *self.trees.entry(cell).or_insert_with(|| {
            place_grove_tree(cfg, cell).map(|tree| PreparedGiant::new(cfg, tree))
        })
    }

    fn neighbours(
        &mut self,
        cfg: &WorldSampleConfig,
        cell: TreeCell,
    ) -> &[Option<PreparedGiant>; 25] {
        let hit = matches!(&self.neighbourhood, Some((cached, _)) if *cached == cell);
        if !hit {
            let neighbours = std::array::from_fn(|i| {
                self.tree(cfg, (cell.0 + i as i32 % 5 - 2, cell.1 + i as i32 / 5 - 2))
            });
            self.neighbourhood = Some((cell, neighbours));
        }
        &self.neighbourhood.get_or_insert_with(|| (cell, std::array::from_fn(|_| None))).1
    }
}

thread_local! {
    static TREE_PLACEMENTS: RefCell<TreePlacements> = RefCell::default();
}

fn grove_tree(cfg: &WorldSampleConfig, cell: (i32, i32)) -> Option<PreparedGiant> {
    TREE_PLACEMENTS.with_borrow_mut(|cache| {
        cache.refresh(cfg);
        cache.tree(cfg, cell)
    })
}

fn canopy_shape(height: f32, lobe: i32) -> (f32, f32) {
    (
        height * (0.62 + 0.15 * lobe as f32),
        height * (0.42 - 0.09 * lobe as f32),
    )
}

/// Conservative upper bound for trees whose crowns can reach this block column.
pub fn tree_top_near(cfg: &WorldSampleConfig, lo: (i32, i32), hi: (i32, i32)) -> Option<i32> {
    let scale = cfg.voxel_meters();
    let min = Vec2::new(lo.0 as f32 + 0.5, lo.1 as f32 + 0.5) * scale;
    let max = Vec2::new(hi.0 as f32 + 0.5, hi.1 as f32 + 0.5) * scale;
    let first = (min / TREE_CELL_M).floor().as_ivec2() - 2;
    let last = (max / TREE_CELL_M).floor().as_ivec2() + 2;
    let mut top = None;
    for z in first.y..=last.y {
        for x in first.x..=last.x {
            let Some(PreparedGiant { tree: g, .. }) = grove_tree(cfg, (x, z)) else {
                continue;
            };
            // The lowest lobe is widest, with at most 3 m offset per axis.
            // At every giant height its reach also covers the roots and limbs.
            let reach = canopy_shape(g.height, 0).1 + 3.0;
            if (g.trunk - g.trunk.clamp(min, max)).abs().max_element() > reach {
                continue;
            }
            let (rise, width) = canopy_shape(g.height, 2);
            let upper = g.base + g.height.max(rise + width * 0.38);
            top = top.max(Some((upper / scale).ceil() as i32));
        }
    }
    top
}

fn tree_block(seed: u32, prepared: &ColumnTree, m: Vec3, varied: bool) -> Option<BlockId> {
    let g = &prepared.tree;
    let d = prepared.distance;
    let flat = Vec2::new(m.x, m.z);
    let up = m.y - g.base;
    if up < -3.0 || up > g.height + 12.0 || d > g.height * 0.55 + 6.0 {
        return None;
    }
    // Trunk with a root flare; a hollow giant has a den with a gap facing out.
    if up < g.height && d <= g.radius * 2.6 + 4.5 {
        let lean = if varied {
            let direction = if g.trunk.x.to_bits() & 1 == 0 {
                1.0
            } else {
                -1.0
            };
            direction * 4.0 * (up / g.height).clamp(0.0, 1.0).powi(2)
        } else {
            0.0
        };
        let trunk_distance = if lean == 0.0 {
            d
        } else {
            flat.distance(g.trunk + Vec2::new(lean, lean * 0.5))
        };
        let flare = 1.0 + 1.6 * (-(up.max(0.0)) / 2.4).exp();
        let taper = if varied {
            1.0 - 0.46 * (up / g.height).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let r = g.radius * flare * taper;
        if trunk_distance < r && up > -3.0 {
            if g.hollow && up >= 0.0 && up < 4.0 && d < r - 0.9 {
                return Some(BlockId::Air);
            }
            if g.hollow && up >= 0.0 && up < 3.0 {
                let toward = (flat - g.trunk).normalize_or_zero();
                let door = (g.trunk - Vec2::ZERO).normalize_or_zero() * -1.0;
                if toward.dot(door) > 0.9 {
                    return Some(BlockId::Air);
                }
            }
            return Some(BlockId::GloamingLog);
        }
    }
    if varied && up < 3.0 && d < g.radius * 3.6 {
        let root = (flat - g.trunk).abs();
        let taper = (1.0 - d / (g.radius * 3.6)).max(0.0);
        // Buttresses spread along two diagonals and taper into the moss.
        if (root.x - root.y).abs() < 0.55 + 1.35 * taper && up < 4.5 * taper - 0.5 {
            return Some(BlockId::GloamingLog);
        }
    }
    // The lowest canopy lobe starts above this, as do the limbs.
    if up <= g.height * 0.45 {
        return None;
    }
    // Canopy: three stacked lobes, widest at the bottom, each a flattened sphere.
    for crown in prepared.crowns.iter().flatten() {
        let e = Vec3::new(
            crown.x,
            (m.y - crown.centre_y) * crown.shape_y * crown.inverse_y,
            crown.z,
        );
        let rim = e.length_squared();
        if rim < 1.0 {
            // Ragged edge: leaves thin out towards the rim.
            if rim < 0.75 || hash3(m.x as i32, m.y as i32, m.z as i32, seed ^ TREE) > rim {
                return Some(BlockId::GloamingLeaves);
            }
        }
    }
    // A few great limbs out to the lowest lobe.
    if up > g.height * 0.45 && up < g.height * 0.66 {
        for &rise in prepared.branch_rises.iter().flatten() {
            if (up - rise).abs() < 0.9 {
                return Some(BlockId::GloamingLog);
            }
        }
    }
    None
}

pub fn column(cfg: &WorldSampleConfig, x: i32, z: i32) -> ColumnSample {
    let vm = cfg.voxel_meters();
    let (mx, mz) = ((x as f32 + 0.5) * vm, (z as f32 + 0.5) * vm);
    let flat = Vec2::new(mx, mz);
    let varied = landmark_layout(cfg);
    let (terrain, region) = forest_ground(cfg.seed, flat, varied, cfg.generator_version);
    let shrine = varied.then(|| shrine_ground(flat, terrain));
    let (g, water) = shrine.unwrap_or((terrain, POOL_M));
    ColumnSample {
        deposit_m: 0.0,
        deposit_bed_surface: BlockId::Dirt,
        height: cfg.blocks_for_height(g.max(water)),
        surface: if g < water {
            BlockId::Water
        } else {
            floor_material(region)
        },
        filler: BlockId::Dirt,
        vegetation_density: 0.0,
        cave: Default::default(),
    }
}

/// The return gate: a 1 m block set into the clearing floor at the origin.
pub fn gate_at(seed: u32, m: Vec3) -> bool {
    if !(0.0..1.0).contains(&m.x) || !(0.0..1.0).contains(&m.z) {
        return false;
    }
    let top = ground(seed, 0.5, 0.5);
    (top - 1.0..top).contains(&m.y)
}

pub fn block(cfg: &WorldSampleConfig, p: IVec3) -> BlockId {
    let vm = cfg.voxel_meters();
    let m = (p.as_vec3() + Vec3::splat(0.5)) * vm;
    BlockColumn::new(cfg, m.x, m.z).block(m.y)
}

fn ruin_column(cfg: &WorldSampleConfig, flat: Vec2) -> Option<crate::romantic::RuinColumn> {
    if cfg.generator_version != engine_voxel::ROMANTIC_REALMS_GENERATOR { return None; }
    let cx = ((flat.x-42.0)/192.0).round() as i32;
    let cz = ((flat.y+82.0)/192.0).round() as i32;
    if (cx!=0 || cz!=0) && hash3(cx,73,cz,cfg.seed)<0.58 { return None; }
    let centre=Vec2::new(cx as f32*192.0+42.0,cz as f32*192.0-82.0);
    let q=flat-centre;
    if q.x.abs()>19.0 || q.y.abs()>30.0 { return None; }
    let base=forest_ground(cfg.seed,centre,landmark_layout(cfg),cfg.generator_version).0.ceil()+1.0;
    Some(crate::romantic::RuinColumn {
        local: Vec3::new(q.x,base,q.y),half:15.0,length:25.0,height:22.0,
        palette:crate::romantic::FOREST,broken:true,seed:cfg.seed,
    })
}

/// The pediments rise above the ordinary ground margin even in a tree gap.
pub fn ruin_bounds(cfg: &WorldSampleConfig, lo: (i32,i32), hi: (i32,i32)) -> Option<(i32,i32)> {
    if cfg.world_type.realm()!=Some(engine_voxel::RealmKind::Gloaming)
        || cfg.generator_version!=engine_voxel::ROMANTIC_REALMS_GENERATOR { return None; }
    let vm=cfg.voxel_meters();
    let min=Vec2::new(lo.0 as f32,lo.1 as f32)*vm;
    let max=Vec2::new((hi.0+1) as f32,(hi.1+1) as f32)*vm;
    let first=((min-Vec2::new(42.0,-82.0))/192.0).round().as_ivec2();
    let last=((max-Vec2::new(42.0,-82.0))/192.0).round().as_ivec2();
    let mut low=f32::INFINITY;
    let mut high=f32::NEG_INFINITY;
    for z in first.y..=last.y { for x in first.x..=last.x {
        let centre=Vec2::new(x as f32*192.0+42.0,z as f32*192.0-82.0);
        let delta=(centre-centre.clamp(min,max)).abs();
        if delta.x>19.0 || delta.y>30.0 { continue; }
        if let Some(ruin)=ruin_column(cfg,centre) {
            low=low.min(ruin.local.y-14.0);high=high.max(ruin.local.y+ruin.height+8.0);
        }
    }}
    (low<=high).then(|| (cfg.blocks_for_height(low),cfg.blocks_for_height(high)))
}

pub(crate) struct BlockColumn {
    trees: [Option<ColumnTree>; 25],
    x: f32,
    z: f32,
    ground: f32,
    gate_top: Option<f32>,
    seed: u32,
    vm: f32,
    undergrowth: Option<BlockId>,
    floor: BlockId,
    shrine: Option<Vec2>,
    water: f32,
    varied: bool,
    monument: Option<crate::romantic::RuinColumn>,
}

impl BlockColumn {
    pub(crate) fn new(cfg: &WorldSampleConfig, x: f32, z: f32) -> Self {
        let seed = cfg.seed;
        let (cx, cz) = (
            (x / TREE_CELL_M).floor() as i32,
            (z / TREE_CELL_M).floor() as i32,
        );
        let flat = Vec2::new(x, z);
        let trees = TREE_PLACEMENTS.with_borrow_mut(|cache| {
            cache.refresh(cfg);
            let mut trees = [None; 25];
            let mut count = 0;
            for g in cache.neighbours(cfg, (cx, cz)).iter().flatten() {
                if flat.distance_squared(g.tree.trunk) <= (g.tree.height * 0.55 + 6.0).powi(2)
                    && let Some(tree) = ColumnTree::new(g, flat)
                {
                    trees[count] = Some(tree);
                    count += 1;
                }
            }
            trees
        });
        let gate_top =
            ((0.0..1.0).contains(&x) && (0.0..1.0).contains(&z)).then(|| ground(seed, 0.5, 0.5));
        let varied = landmark_layout(cfg);
        let (terrain, region) = forest_ground(seed, flat, varied, cfg.generator_version);
        let shrine =
            (varied && flat.distance_squared(SHRINE) < 13.0_f32.powi(2)).then_some(flat - SHRINE);
        let (ground, water) = if varied {
            shrine_ground(flat, terrain)
        } else {
            (terrain, POOL_M)
        };
        let undergrowth = if engine_voxel::is_realm_landscape_generator(cfg.generator_version)
            && flat.length_squared() > 64.0
        {
            let patch = value_noise2(x / 13.0, z / 13.0, seed ^ CAP.rotate_left(7));
            let spot = hash3(x.floor() as i32, 1, z.floor() as i32, seed ^ CAP);
            if ground < POOL_M + 2.4 && spot > 0.65 {
                Some(BlockId::Dripleaf)
            } else if patch > 0.65 && spot > 0.60 {
                Some(BlockId::Orchid)
            } else if patch < 0.38 && spot > 0.55 {
                Some(BlockId::Lavender)
            } else {
                None
            }
        } else {
            None
        };
        let monument = ruin_column(cfg, flat);
        Self {
            trees,
            x,
            z,
            ground,
            gate_top,
            seed,
            vm: cfg.voxel_meters(),
            undergrowth,
            floor: floor_material(region),
            shrine,
            water,
            varied,
            monument,
        }
    }

    pub(crate) fn block(&self, y: f32) -> BlockId {
        let m = Vec3::new(self.x, y, self.z);
        let seed = self.seed;
        let vm = self.vm;
        if self
            .gate_top
            .is_some_and(|top| (top - 1.0..top).contains(&y))
        {
            return BlockId::GloamingGate;
        }
        if let Some(offset) = self.shrine
            && let Some(block) = shrine_block(offset, y)
        {
            return block;
        }
        if let Some(b) = self.monument.and_then(|r| r.block(y)) { return b; }
        for tree in self.trees.iter().map_while(Option::as_ref) {
            if let Some(block) = tree_block(seed, tree, m, self.varied) {
                return block;
            }
        }
        let g = self.ground;
        let depth = g - m.y;
        if depth > 0.0 {
            return if depth < 1.0 {
                if g < self.water + 0.4 {
                    BlockId::Mud
                } else {
                    self.floor
                }
            } else if depth < 4.0 {
                BlockId::Dirt
            } else {
                BlockId::Stone
            };
        }
        if m.y < self.water {
            return BlockId::Water;
        }
        // Glowcaps: clusters on the moss, the forest's own light.
        if depth > -vm * 1.01 && g > POOL_M + 0.4 {
            let patch = value_noise2(m.x / 11.0, m.z / 11.0, seed ^ CAP);
            let cell = (Vec2::new(m.x, m.z) / 1.3).floor();
            if patch > 0.74 && hash3(cell.x as i32, 0, cell.y as i32, seed ^ CAP) > 0.55 {
                return BlockId::AmberCap;
            }
        }
        if depth > -vm
            && let Some(block) = self.undergrowth
        {
            return block;
        }
        BlockId::Air
    }
}

fn floor_material(region: f32) -> BlockId {
    if region > 0.68 {
        BlockId::GroveMoss
    } else {
        BlockId::GloamingMoss
    }
}

fn shrine_ground(flat: Vec2, terrain: f32) -> (f32, f32) {
    let offset = flat - SHRINE;
    let (height, water) = if offset.length_squared() < 13.0_f32.powi(2) {
        let radius = offset.length();
        let shelf = if radius < 6.2 {
            23.0
        } else if radius < 7.4 {
            25.0
        } else {
            28.0
        };
        let bank = ((radius - 10.0) / 3.0).clamp(0.0, 1.0);
        let water = if radius < SHRINE_POOL_RADIUS_M {
            SHRINE_POOL_LEVEL_M
        } else {
            POOL_M
        };
        (shelf + (terrain - shelf) * bank * bank, water)
    } else {
        (terrain, POOL_M)
    };
    if (9.0..21.0).contains(&offset.y) && offset.x.abs() < 5.5 {
        let side = ((5.5 - offset.x.abs()) / 3.0).clamp(0.0, 1.0);
        let end = ((21.0 - offset.y) / 4.0).clamp(0.0, 1.0);
        return (height + (29.0 - height) * side * end, water);
    }
    (height, water)
}

/// A flooded court, approached by a dry stair and ringed by broken pillars.
fn shrine_block(offset: Vec2, y: f32) -> Option<BlockId> {
    if !(23.0..38.0).contains(&y) {
        return None;
    }
    let radius = offset.length();
    if (7.4..10.0).contains(&radius) && (27.0..29.0).contains(&y) {
        return Some(if y >= 28.0 {
            BlockId::CarvedStone
        } else {
            BlockId::Basalt
        });
    }
    if offset.x.abs() < 1.5 && (4.0..13.0).contains(&offset.y) {
        let step = 26.0 + ((offset.y - 4.0) * 0.5).floor();
        if (step - 2.0..step).contains(&y) {
            return Some(BlockId::CarvedStone);
        }
    }
    if radius < 2.1 && (23.0..29.0).contains(&y) {
        return Some(if y >= 28.0 {
            BlockId::StarTile
        } else {
            BlockId::Basalt
        });
    }
    if radius < 1.0 && (29.0..32.0).contains(&y) {
        return Some(BlockId::Sunstone);
    }
    if (7.0..10.0).contains(&radius) && (29.0..38.0).contains(&y) {
        for (center, cap) in [
            (Vec2::new(6.0, 6.0), 37.0),
            (Vec2::new(-6.0, 6.0), 37.0),
            (Vec2::new(-8.0, 0.0), 34.0),
            (Vec2::new(6.0, -6.0), 32.0),
        ] {
            if (offset - center).abs().max_element() < 1.05 && y < cap {
                return Some(if y >= cap - 1.0 {
                    BlockId::Sunstone
                } else {
                    BlockId::CarvedStone
                });
            }
        }
    }
    if (35.0..37.0).contains(&y)
        && (offset.y - 6.0).abs() < 0.95
        && (3.4..6.6).contains(&offset.x.abs())
    {
        return Some(BlockId::GildedRelief);
    }
    None
}

/// Feet position in voxels: on the clearing floor beside the gate.
pub fn spawn(cfg: &WorldSampleConfig) -> Vec3 {
    let at = Vec3::new(3.5, 0.0, 0.5);
    let vm = cfg.voxel_meters();
    let centre = ((at / vm).floor() + Vec3::splat(0.5)) * vm;
    let top = (ground(cfg.seed, centre.x, centre.z) / vm - 0.5).ceil();
    Vec3::new(at.x / vm, top + 0.02 / vm, at.z / vm)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(scale: crate::VoxelScalePreset) -> WorldSampleConfig {
        WorldSampleConfig {
            generator_version: crate::CURRENT_GENERATOR_VERSION,
            seed: 7,
            world_type: crate::WorldType::Realm(crate::RealmKind::Gloaming),
            voxel_scale: scale,
            planet: None,
        }
    }

    /// Arrival stands on moss in the clearing beside the return gate.
    #[test]
    fn arrival_is_in_the_clearing() {
        for scale in [
            crate::VoxelScalePreset::OneMeter,
            crate::VoxelScalePreset::QuarterMeter,
        ] {
            let c = cfg(scale);
            let feet = spawn(&c);
            let cell = feet.floor().as_ivec3();
            for dy in 0..=(2.0 / c.voxel_meters()).ceil() as i32 {
                assert!(
                    !block(&c, cell + IVec3::Y * dy).is_solid(),
                    "headroom at {scale:?}"
                );
            }
            assert!(
                block(&c, cell - IVec3::Y).is_solid(),
                "footing at {scale:?}"
            );
            let gate = (Vec3::new(0.5, ground(c.seed, 0.5, 0.5) - 0.5, 0.5) / c.voxel_meters())
                .floor()
                .as_ivec3();
            assert_eq!(block(&c, gate), BlockId::GloamingGate);
        }
    }

    /// The woods are dense: most tree cells hold a giant.
    #[test]
    fn giants_fill_the_forest() {
        let n = (-8..8)
            .flat_map(|z| (-8..8).map(move |x| (x, z)))
            .filter(|&c| giant(7, c).is_some())
            .count();
        assert!((110..230).contains(&n), "{n} of 256 cells hold a giant");
    }
}
