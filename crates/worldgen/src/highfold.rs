//! The Highfold: islands hanging over a shallow sea. Each 88 m cell may hold
//! one island: a grassed top, a stone core and a long tapering keel that
//! trails roots. Everything is in world metres, the same at every voxel scale.
//!
//! No historical world is a Highfold realm, so this first layout needs no
//! generator gate. Any later change to it must gate on `generator_version`.
use crate::{BlockId, ColumnSample, WorldSampleConfig, hash3, value_noise2, value_noise3};
use glam::{IVec3, Vec2, Vec3};

/// Sea surface and floor.
pub const SEA_M: f32 = 8.0;
const SEABED_M: f32 = -18.0;
/// Island cell edge.
const CELL_M: f32 = 88.0;
/// The arrival island over the origin.
const HOME_TOP_M: f32 = 120.0;
const HOME_R: f32 = 30.0;

const ISLE: u32 = 0x4849_4746;
const TREE: u32 = 0x5452_4545;
mod archipelago;
mod woodland;

#[derive(Clone, Copy, Debug, PartialEq)]
enum IslandBiome {
    Legacy,
    Meadow,
    Grove,
    Crags,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Island {
    pub centre: Vec2,
    pub top: f32,
    pub radius: f32,
    /// Keel depth below the top.
    pub keel: f32,
    biome: IslandBiome,
    detailed: bool,
    form: u8,
}

/// The island of a cell, or None for open sky. The origin cell always holds
/// the arrival island.
pub fn island(seed: u32, cell: (i32, i32)) -> Option<Island> {
    if cell == (0, 0) {
        return Some(Island {
            centre: Vec2::ZERO,
            top: HOME_TOP_M,
            radius: HOME_R,
            keel: HOME_R * 1.3,
            biome: IslandBiome::Legacy,
            detailed: false, form: 0,
        });
    }
    // Keep the arrival island clear of neighbours that would crowd it.
    if cell.0.abs() <= 1 && cell.1.abs() <= 1 && hash3(cell.0, 1, cell.1, seed ^ ISLE) < 0.5 {
        return None;
    }
    if hash3(cell.0, 0, cell.1, seed ^ ISLE) < 0.38 {
        return None;
    }
    let j = |k: i32| hash3(cell.0, k, cell.1, seed ^ ISLE);
    let radius = 10.0 + 24.0 * j(2) * j(2);
    Some(Island {
        centre: Vec2::new(
            (cell.0 as f32 + 0.25 + 0.5 * j(3)) * CELL_M,
            (cell.1 as f32 + 0.25 + 0.5 * j(4)) * CELL_M,
        ),
        top: 60.0 + 140.0 * j(5),
        radius,
        keel: radius * (0.8 + 0.9 * j(6)),
        biome: IslandBiome::Legacy,
            detailed: false, form: 0,
    })
}

fn terrain_island(cfg: &WorldSampleConfig, cell: (i32, i32)) -> Option<Island> {
    if matches!(cfg.generator_version, engine_voxel::REALM_ARCHIPELAGO_GENERATOR | engine_voxel::ROMANTIC_REALMS_GENERATOR) {return archipelago::island(cfg,cell);}
    let mut island = island(cfg.seed, cell)?;
    if !engine_voxel::is_realm_landmark_generator(cfg.generator_version) {
        return Some(island);
    }
    island.detailed = cfg.generator_version == engine_voxel::REALM_ECOLOGY_GENERATOR;
    let x = island.centre.x;
    let z = island.centre.y;
    let moisture = value_noise2(x / 260.0, z / 260.0, cfg.seed ^ TREE);
    let uplift = value_noise2(x / 195.0, z / 195.0, cfg.seed ^ ISLE);
    island.biome = if cell == (0, 0) {
        IslandBiome::Meadow
    } else if uplift > 0.62 {
        IslandBiome::Crags
    } else if moisture > 0.48 {
        IslandBiome::Grove
    } else {
        IslandBiome::Meadow
    };
    if cell != (0, 0) {
        // Connected heights across a chain, with the original cell jitter
        // retained so nearby islands still sit on different ledges.
        island.top = 76.0 + uplift * 102.0 + (island.top - 130.0) * 0.55;
        island.radius = (island.radius * 1.12 + 4.0).min(42.0);
        island.keel *= if island.biome == IslandBiome::Crags {
            1.48
        } else {
            0.85
        };
    }
    Some(island)
}

fn cell_of(cfg:&WorldSampleConfig,x: f32, z: f32) -> (i32, i32) {
    let cell=if matches!(cfg.generator_version, engine_voxel::REALM_ARCHIPELAGO_GENERATOR | engine_voxel::ROMANTIC_REALMS_GENERATOR) {archipelago::CELL}else{CELL_M};
    ((x / cell).floor() as i32, (z / cell).floor() as i32)
}
fn reach_cells(cfg:&WorldSampleConfig)->i32 {if matches!(cfg.generator_version, engine_voxel::REALM_ARCHIPELAGO_GENERATOR | engine_voxel::ROMANTIC_REALMS_GENERATOR){2}else{1}}

/// Conservative vertical range of island geometry overlapping a chunk column.
pub fn island_bounds(
    cfg: &WorldSampleConfig,
    lo: (i32, i32),
    hi: (i32, i32),
) -> Option<(i32, i32)> {
    let scale = cfg.voxel_meters();
    let min = Vec2::new(lo.0 as f32, lo.1 as f32) * scale;
    let max = (Vec2::new(hi.0 as f32, hi.1 as f32) + Vec2::ONE) * scale;
    let first = cell_of(cfg,min.x, min.y);
    let last = cell_of(cfg,max.x, max.y);
    let mut bottom = i32::MAX;
    let mut top = i32::MIN;
    for z in first.1 - reach_cells(cfg)..=last.1 + reach_cells(cfg) {
        for x in first.0 - reach_cells(cfg)..=last.0 + reach_cells(cfg) {
            let Some(isle) = terrain_island(cfg, (x, z)) else {
                continue;
            };
            let reach = horizontal_reach(
                &isle,
                engine_voxel::is_realm_landscape_generator(cfg.generator_version),
            );
            if isle.centre.distance(isle.centre.clamp(min, max)) > reach * isle.radius {
                continue;
            }
            bottom = bottom.min(((isle.top - 1.25 * isle.keel - 14.0) / scale).floor() as i32);
            top = top.max(
                ((isle.top
                    + if isle.form>0 {
                        95.0
                    } else if isle.detailed {
                        41.0
                    } else if isle.biome == IslandBiome::Legacy {
                        18.0
                    } else {
                        27.0
                    })
                    / scale)
                    .ceil() as i32,
            );
        }
    }
    if engine_voxel::is_realm_landmark_generator(cfg.generator_version)
        && min.x < 13.0
        && max.x > -5.0
        && min.y < -15.0
        && max.y > -23.0
    {
        bottom = bottom.min((108.0 / scale).floor() as i32);
        top = top.max((136.0 / scale).ceil() as i32);
    }
    (bottom <= top).then_some((bottom, top))
}

/// Height of the grass top at `x, z`, with `d` the warped radial distance.
fn surface(seed: u32, isle: &Island, x: f32, z: f32, d: f32) -> f32 {
    let original =
        isle.top + (1.0 - d * d) * 3.5 + (value_noise2(x / 9.0, z / 9.0, seed ^ ISLE) - 0.5) * 2.0;
    if isle.form>0 {return original+archipelago::relief(seed,isle,x,z,d);}
    if isle.biome == IslandBiome::Legacy {
        return original;
    }
    let relief = match isle.biome {
        IslandBiome::Crags => 17.0,
        IslandBiome::Grove => 9.0,
        _ => 7.0,
    };
    let broad = value_noise2(x / 24.0, z / 24.0, seed ^ ISLE.rotate_left(13));
    let grain = value_noise2(x / 6.0, z / 6.0, seed ^ ISLE.rotate_left(19));
    let rough = (broad - 0.36) * relief + (grain - 0.5) * 3.5;
    let relief_weight = if isle.centre == Vec2::ZERO {
        ((Vec2::new(x, z).length() - 7.0) / 9.0).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let ridge = if isle.detailed {
        // A coherent rock shoulder, with a lower saddle available for building.
        let local = Vec2::new(x, z) - isle.centre;
        let spine = 1.0 - (local.x * 0.045 + (local.y * 0.055).sin() * 0.45).abs().min(1.0);
        let erosion = value_noise2(x / 4.5, z / 4.5, seed ^ TREE.rotate_left(12));
        (spine * spine * 4.0 - erosion * 1.4) * (1.0 - d).max(0.0)
    } else { 0.0 };
    original + (rough + ridge) * relief_weight
}

fn horizontal_reach(isle: &Island, sculpted: bool) -> f32 {
    if isle.biome != IslandBiome::Legacy {
        1.65
    } else if sculpted {
        1.52
    } else {
        1.22
    }
}

fn surface_distance(seed: u32, isle: &Island, x: f32, z: f32) -> f32 {
    let warp = 0.78 + 0.44 * value_noise2(x / 17.0, z / 17.0, seed ^ ISLE.rotate_left(3));
    (Vec2::new(x, z) - isle.centre).length() / (isle.radius * warp)
}

/// Top of the arrival island over the origin metre.
fn home_top(seed: u32) -> f32 {
    let Some(isle) = island(seed, (0, 0)) else {
        return HOME_TOP_M;
    };
    let d = surface_distance(seed, &isle, 0.5, 0.5);
    surface(seed, &isle, 0.5, 0.5, d)
}

/// Solid island material at `m`, or None for air. `d` is the horizontal
/// distance to the island centre over its radius, warped by noise so no
/// island is a disc.
fn sculpted_distance(seed: u32, isle: &Island, x: f32, z: f32, sculpted: bool) -> f32 {
    if isle.form>0 {return archipelago::distance(seed,isle,x,z);}
    let base = surface_distance(seed, isle, x, z);
    let delta = Vec2::new(x, z) - isle.centre;
    if !sculpted || (isle.centre == Vec2::ZERO && delta.length_squared() < 64.0) {
        return base;
    }
    let direction = delta.normalize_or_zero();
    let axis = if isle.top.to_bits() & 1 == 0 {
        Vec2::X
    } else {
        Vec2::Y
    };
    let stretch = 0.80 + 0.44 * direction.dot(axis).powi(2);
    if isle.biome == IslandBiome::Legacy {
        return base / stretch;
    }
    // Coherent coves and shoulders break away from the main outline.
    let embayment = value_noise2(x / 12.0, z / 12.0, seed ^ ISLE.rotate_left(21));
    base / (stretch * (0.78 + 0.31 * embayment))
}

fn island_block(
    seed: u32,
    isle: &Island,
    m: Vec3,
    sculpted: bool,
    d: f32,
    top: f32,
) -> Option<BlockId> {
    let height = if isle.form>0 {
        65.0
    } else if isle.detailed {
        23.0
    } else if isle.biome != IslandBiome::Legacy {
        19.0
    } else if sculpted {
        5.45
    } else {
        4.5
    };
    if m.y > isle.top + height || m.y < isle.top - isle.keel * 1.25 || d >= 1.0 {
        return None;
    }
    // Top: a low dome with hummocks; keel: a cone with a ragged underside.
    if sculpted
        && m.y >= top
        && m.y < top + 0.95
        && Vec2::new(m.x, m.z).length_squared() > 64.0
        && value_noise2(m.x / 13.0, m.z / 13.0, seed ^ TREE) > 0.69
        && hash3(m.x.floor() as i32, 3, m.z.floor() as i32, seed ^ TREE) > 0.72
    {
        return Some(BlockId::Lavender);
    }
    let rag = value_noise3(m.x / 6.0, m.y / 6.0, m.z / 6.0, seed ^ ISLE.rotate_left(9));
    let profile = match isle.biome {
        IslandBiome::Meadow => (1.0 - d * d).powf(0.78),
        IslandBiome::Grove => (1.0 - d).powf(0.47),
        _ => (1.0 - d).powf(0.7),
    };
    let bottom = isle.top - isle.keel * profile * (0.75 + 0.5 * rag);
    if m.y > top || m.y < bottom {
        return None;
    }
    if isle.form>0 && archipelago::arch_void(isle,m,top) {return None;}
    let depth = top - m.y;
    Some(if depth < 1.0 {
        surface_material(isle, d)
    } else if depth < 3.5 {
        BlockId::Dirt
    } else if rag > 0.78 && depth > 6.0 {
        BlockId::Crystal
    } else if sculpted && (m.y + m.x * 0.08 - m.z * 0.05).rem_euclid(8.0) < 1.7 {
        BlockId::Basalt
    } else {
        BlockId::Limestone
    })
}

fn surface_material(isle: &Island, distance: f32) -> BlockId {
    match isle.biome {
        IslandBiome::Crags if distance > 0.58 => BlockId::Limestone,
        IslandBiome::Crags => BlockId::SnowGrass,
        IslandBiome::Grove => BlockId::GroveMoss,
        _ => BlockId::Grass,
    }
}

/// Roots trailing under a keel, and a sparse tree on top.
fn growth(seed: u32, isle: &Island, m: Vec3, vm: f32) -> Option<BlockId> {
    let flat = Vec2::new(m.x, m.z) - isle.centre;
    let d = flat.length() / isle.radius;
    if d >= 1.0 {
        return None;
    }
    let legacy = isle.biome == IslandBiome::Legacy;
    // Trees: one candidate per 9 m cell, with a thinner treeline on the crags.
    let tc = (Vec2::new(m.x, m.z) / 9.0).floor();
    let (tx, tz) = (tc.x as i32, tc.y as i32);
    let spacing = match isle.biome {
        IslandBiome::Meadow => 0.82,
        IslandBiome::Grove => 0.31,
        IslandBiome::Crags => 0.73,
        IslandBiome::Legacy => 0.55,
    };
    let home_tree = !legacy && isle.centre == Vec2::ZERO && (tx, tz) == (-2, 1);
    if (isle.top - 4.0..isle.top + if isle.detailed { 40.0 } else { 26.0 }).contains(&m.y)
        && (home_tree || hash3(tx, 0, tz, seed ^ TREE) > spacing)
    {
        let trunk =
            (tc + Vec2::new(
                if isle.detailed { 0.43 + 0.14 * hash3(tx, 1, tz, seed ^ TREE) } else { 0.3 + 0.4 * hash3(tx, 1, tz, seed ^ TREE) },
                if isle.detailed { 0.43 + 0.14 * hash3(tx, 2, tz, seed ^ TREE) } else { 0.3 + 0.4 * hash3(tx, 2, tz, seed ^ TREE) },
            )) * 9.0;
        let td = (trunk - isle.centre).length() / isle.radius;
        let near_arch = !legacy
            && isle.centre == Vec2::ZERO
            && trunk.distance_squared(Vec2::new(4.0, -19.0)) < 100.0;
        if td < 0.75 && !near_arch {
            let ground = if legacy {
                isle.top + (1.0 - td * td) * 3.5 + 0.5
            } else {
                let trunk_distance = sculpted_distance(seed, isle, trunk.x, trunk.y, true);
                if trunk_distance >= 1.0 {
                    return None;
                }
                surface(seed, isle, trunk.x, trunk.y, trunk_distance)
            };
            let height = if isle.detailed { 7.0 + 6.0 * hash3(tx, 3, tz, seed ^ TREE) } else { 5.0 + 4.0 * hash3(tx, 3, tz, seed ^ TREE) };
            let h = Vec2::new(m.x, m.z).distance(trunk);
            if h < 0.5 && m.y > ground - 1.0 && m.y < ground + height {
                return Some(BlockId::Log);
            }
            let crown = Vec3::new(trunk.x, ground + height, trunk.y);
            if isle.biome == IslandBiome::Crags {
                let profile = ((ground + height + 1.5 - m.y) / 5.5).clamp(0.0, 1.0);
                if m.y > ground + height - 4.0 && m.y < ground + height + 1.5 && h < 3.0 * profile {
                    return Some(BlockId::PineLeaves);
                }
            } else {
                let delta = m - crown;
                let crown_radius = 2.8 + hash3(tx, 4, tz, seed ^ TREE);
                let shape = if isle.biome == IslandBiome::Grove {
                    Vec3::new(0.83, 1.38, 1.0)
                } else {
                    Vec3::ONE
                };
                if isle.detailed && m.y > ground + 1.5 {
                    // Forks support offset crown lobes; retain a compact envelope
                    // inside each 9 m tree cell to avoid clipping at cell edges.
                    let angle = hash3(tx, 8, tz, seed ^ TREE) * std::f32::consts::TAU;
                    let axis = Vec3::new(angle.cos(), 0.0, angle.sin());
                    for side in [-1.0_f32, 1.0] {
                        let start = Vec3::new(trunk.x, ground + height * 0.38, trunk.y);
                        let rise = if side < 0.0 { 0.66 } else { 0.94 };
                        let end = Vec3::new(trunk.x, ground + height * rise, trunk.y) + axis * side * 1.1;
                        let branch = end - start;
                        let t = ((m - start).dot(branch) / branch.length_squared()).clamp(0.0, 1.0);
                        if m.distance(start + branch * t) < (0.30 * (1.0 - t * 0.55)).max(vm * 0.55) {
                            return Some(BlockId::Log);
                        }
                        let q = (m - end) * Vec3::new(1.0, 0.92, 1.0);
                        if q.length() < (crown_radius * 0.73).min(2.65) {
                            return Some(BlockId::Leaves);
                        }
                    }
                } else if (delta * shape).length() < crown_radius && m.y > ground + 2.0 {
                    return Some(BlockId::Leaves);
                }
            }
        }
    }
    // Roots: thin vertical strands hanging below the keel rim.
    let rc = (Vec2::new(m.x, m.z) / 2.0).floor();
    let (rx, rz) = (rc.x as i32, rc.y as i32);
    if hash3(rx, 5, rz, seed ^ TREE) > 0.93 && d < 0.85 {
        let strand = (rc + Vec2::splat(0.5)) * 2.0;
        if Vec2::new(m.x, m.z).distance(strand) < vm.max(0.3) {
            let length = 4.0 + 10.0 * hash3(rx, 6, rz, seed ^ TREE);
            let under = isle.top - isle.keel * (1.0 - d).powf(0.7) * 0.75;
            if m.y < under && m.y > under - length {
                return Some(BlockId::Vines);
            }
        }
    }
    None
}

fn column_surface(cfg: &WorldSampleConfig, mx: f32, mz: f32) -> (f32, BlockId, Option<IslandBiome>) {
    let (cx, cz) = cell_of(cfg,mx, mz);
    let sculpted = engine_voxel::is_realm_landscape_generator(cfg.generator_version);
    let point = Vec2::new(mx, mz);
    let mut top = SEA_M;
    let mut material = BlockId::Water;
    let mut biome = None;
    for dz in -reach_cells(cfg)..=reach_cells(cfg) {
        for dx in -reach_cells(cfg)..=reach_cells(cfg) {
            if let Some(isle) = terrain_island(cfg, (cx + dx, cz + dz)) {
                let reach = isle.radius * horizontal_reach(&isle, sculpted) * 1.01;
                if point.distance_squared(isle.centre) > reach * reach { continue; }
                let distance = sculpted_distance(cfg.seed, &isle, mx, mz, sculpted);
                if distance < 1.0 {
                    let height = surface(cfg.seed, &isle, mx, mz, distance);
                    if height > top {
                        top = height;
                        material = surface_material(&isle, distance);
                        biome = Some(isle.biome);
                    }
                }
            }
        }
    }
    (top, material, biome)
}

/// The biome of the highest island in this column, or open water and sky.
pub fn biome(cfg: &WorldSampleConfig, x: f32, z: f32) -> crate::landscape::Biome {
    use crate::landscape::Biome;
    match column_surface(cfg, x, z).2 {
        Some(IslandBiome::Meadow | IslandBiome::Legacy) => Biome::Meadow,
        Some(IslandBiome::Grove) => Biome::CloudForest,
        Some(IslandBiome::Crags) => Biome::Alpine,
        None => Biome::Coast,
    }
}

pub fn column(cfg: &WorldSampleConfig, x: i32, z: i32) -> ColumnSample {
    let vm = cfg.voxel_meters();
    let (top, material, _) = column_surface(cfg, (x as f32 + 0.5) * vm, (z as f32 + 0.5) * vm);
    ColumnSample {
        deposit_m: 0.0,
        deposit_bed_surface: BlockId::Sand,
        height: cfg.blocks_for_height(top),
        surface: material,
        filler: BlockId::Limestone,
        vegetation_density: 0.0,
        cave: Default::default(),
    }
}

pub fn block(cfg: &WorldSampleConfig, p: IVec3) -> BlockId {
    let vm = cfg.voxel_meters();
    let m = (p.as_vec3() + Vec3::splat(0.5)) * vm;
    BlockColumn::new(cfg, m.x, m.z).block(m.y)
}

pub(crate) struct BlockColumn {
    islands: [Option<(Island, f32, f32)>; 25],
    trees: Vec<woodland::TreeColumn>,
    gate_top: Option<f32>,
    x: f32,
    z: f32,
    seed: u32,
    vm: f32,
    sculpted: bool,
    landmark: bool,
    monument: Option<crate::romantic::RuinColumn>,
}

impl BlockColumn {
    pub(crate) fn new(cfg: &WorldSampleConfig, x: f32, z: f32) -> Self {
        let (cx, cz) = cell_of(cfg,x, z);
        let seed = cfg.seed;
        let sculpted = engine_voxel::is_realm_landscape_generator(cfg.generator_version);
        let mut islands = [None; 25];
        let mut count = 0;
        for dz in -reach_cells(cfg)..=reach_cells(cfg) {
            for dx in -reach_cells(cfg)..=reach_cells(cfg) {
                let Some(isle) = terrain_island(cfg, (cx + dx, cz + dz)) else {
                    continue;
                };
                let reach = isle.radius * horizontal_reach(&isle, sculpted);
                if Vec2::new(x, z).distance_squared(isle.centre) > reach * reach {
                    continue;
                }
                let d = sculpted_distance(seed, &isle, x, z, sculpted);
                let top = surface(seed, &isle, x, z, d);
                islands[count] = Some((isle, d, top));
                count += 1;
            }
        }
        let gate_top = ((0.0..1.0).contains(&x) && (0.0..1.0).contains(&z)).then(|| home_top(seed));
        let landmark = engine_voxel::is_realm_landmark_generator(cfg.generator_version);
        let trees=if matches!(cfg.generator_version, engine_voxel::REALM_ARCHIPELAGO_GENERATOR | engine_voxel::ROMANTIC_REALMS_GENERATOR) {woodland::column(cfg,x,z,&islands)}else{Vec::new()};
        let monument = (cfg.generator_version == engine_voxel::ROMANTIC_REALMS_GENERATOR).then(|| {
            islands.iter().flatten().find_map(|(isle, _, _)| {
                let home = isle.centre == Vec2::ZERO;
                if !home && (isle.biome == IslandBiome::Crags || isle.radius < 55.0 || hash3(isle.centre.x as i32, 17, isle.centre.y as i32, seed) < 0.48) { return None; }
                let centre = if home { Vec2::new(12.0, 8.0) } else { isle.centre };
                let half = if home { 7.0 } else { 15.0 };
                let length = if home { 9.0 } else { 24.0 };
                if (x-centre.x).abs() > half + 4.0 || (z-centre.y).abs() > length + 5.0 { return None; }
                let base = if home { home_top(seed) } else { surface(seed, isle, centre.x, centre.y, 0.0) };
                Some(crate::romantic::RuinColumn {
                    local: Vec3::new(x-centre.x, base.ceil()+1.0, z-centre.y),
                    half, length, height: if home { 16.0 } else { 23.0 },
                    palette: crate::romantic::IVORY, broken: !home, seed,
                })
            })
        }).flatten();
        Self {
            islands,
            trees,
            gate_top,
            x,
            z,
            seed,
            vm: cfg.voxel_meters(),
            sculpted,
            landmark,
            monument,
        }
    }

    pub(crate) fn block(&self, y: f32) -> BlockId {
        if y < SEABED_M {
            return BlockId::Sand;
        }
        if y < SEA_M {
            return BlockId::Water;
        }
        if self
            .gate_top
            .is_some_and(|top| (top - 1.0..top).contains(&y))
        {
            return BlockId::HighfoldGate;
        }
        let m = Vec3::new(self.x, y, self.z);
        if let Some(b) = self.monument.and_then(|r| r.block(y)) { return b; }
        if self.landmark
            && let Some(block) = wind_arch(m)
        {
            return block;
        }
        for (isle, d, top) in self.islands.iter().map_while(Option::as_ref) {
            if let Some(block) = island_block(self.seed, isle, m, self.sculpted, *d, *top)
                .or_else(|| if isle.form==0 {growth(self.seed, isle, m, self.vm)}else{None})
            {
                return block;
            }
        }
        for tree in &self.trees {if let Some(b)=tree.block(m) {return b;}}
        BlockId::Air
    }
}

/// A sheltered, walk-through limestone arch with exposed crystal seams.
fn wind_arch(m: Vec3) -> Option<BlockId> {
    let x = (m.x - 4.0).abs();
    let z = (m.z + 19.0 + (m.x - 4.0) * 0.13).abs();
    if x >= 8.6 || z >= 3.0 || !(110.0..136.0).contains(&m.y) {
        return None;
    }
    if m.y < 125.0 {
        // The broad feet taper into the shoulders of the arch.
        let width = 1.7 + (125.0 - m.y) * 0.13;
        if (x - 5.9).abs() < width && z < (width * 0.87).min(2.9) {
            return Some(if m.y.rem_euclid(6.0) < 0.9 {
                BlockId::Basalt
            } else {
                BlockId::Limestone
            });
        }
        return None;
    }
    let y = m.y - 125.0;
    let outer = (x / 8.5).powi(2) + (y / 11.0).powi(2) + (z / 3.0).powi(2);
    let inner = (x / 4.4).powi(2) + (y / 7.9).powi(2);
    if outer >= 1.0 || inner <= 1.0 {
        return None;
    }
    Some(if z < 1.35 && inner < 1.30 && y > 3.0 {
        BlockId::Crystal
    } else if (y + x * 0.26).rem_euclid(6.8) < 1.1 {
        BlockId::Basalt
    } else {
        BlockId::Limestone
    })
}

/// The return shaft: a 1 m block set into the arrival island's top.
pub fn shaft_at(seed: u32, m: Vec3) -> bool {
    if !(0.0..1.0).contains(&m.x) || !(0.0..1.0).contains(&m.z) || (m.y - HOME_TOP_M).abs() > 8.0 {
        return false;
    }
    let top = home_top(seed);
    (top - 1.0..top).contains(&m.y)
}

/// Feet position in voxels: on the arrival island beside the shaft.
pub fn spawn(cfg: &WorldSampleConfig) -> Vec3 {
    let vm = cfg.voxel_meters();
    let at = Vec3::new(3.5, 0.0, 0.5);
    let cell = (at / vm).floor().as_ivec3();
    let low = ((HOME_TOP_M - 12.0) / vm).floor() as i32;
    let high = ((HOME_TOP_M + 8.0) / vm).ceil() as i32;
    let support = (low..=high)
        .rev()
        .find(|&y| block(cfg, IVec3::new(cell.x, y, cell.z)).is_solid())
        .unwrap_or((HOME_TOP_M / vm) as i32);
    Vec3::new(at.x / vm, (support + 1) as f32 + 0.02 / vm, at.z / vm)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(scale: crate::VoxelScalePreset) -> WorldSampleConfig {
        WorldSampleConfig {
            generator_version: crate::CURRENT_GENERATOR_VERSION,
            seed: 7,
            world_type: crate::WorldType::Realm(crate::RealmKind::Highfold),
            voxel_scale: scale,
            planet: None,
        }
    }

    /// Arrival stands on grass with clear headroom, beside the return shaft.
    #[test]
    fn arrival_is_on_the_home_island() {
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
            let shaft = (Vec3::new(0.5, home_top(c.seed) - 0.5, 0.5) / c.voxel_meters())
                .floor()
                .as_ivec3();
            assert_eq!(block(&c, shaft), BlockId::HighfoldGate);
        }
    }

    /// Islands are common enough to hop between and rare enough to fall past.
    #[test]
    fn islands_fill_part_of_the_sky() {
        let mut n = 0;
        for z in -10..10 {
            for x in -10..10 {
                n += usize::from(island(7, (x, z)).is_some());
            }
        }
        assert!((150..320).contains(&n), "{n} of 400 cells hold an island");
    }
}
