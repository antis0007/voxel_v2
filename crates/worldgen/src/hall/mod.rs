//! Hall of the Crimson King: one hanging precinct and its charted arches.
mod geom;
mod plan;
#[cfg(test)]
mod tests;

use crate::{BlockId, ColumnSample, WorldSampleConfig, WorldType};
use geom::{COURT_Y, CHOIR_Y, THRONE_Y};
use glam::{IVec3, Vec2, Vec3};

pub const VERSION: u32 = 106;
pub const FURNACE: u32 = 46;
pub const ASTRONOMER: u32 = 47;
pub const FURNACE_SITE: IVec3 = IVec3::new(-40, 500, 0);
pub const ASTRONOMER_SITE: IVec3 = IVec3::new(0, 501, 0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chart {
    Hall,
    Hills,
    Nether,
    Manyfold,
}

pub fn column(cfg: &WorldSampleConfig, x: i32, z: i32) -> ColumnSample {
    let mx = (x as f32 + 0.5) * cfg.voxel_meters();
    let mz = (z as f32 + 0.5) * cfg.voxel_meters();
    let top = geom::floor_top(mx, mz).unwrap_or(geom::CRUST);
    let height = cfg.blocks_for_height(top - cfg.voxel_meters());
    let surface = if geom::shape_at(mx, mz).is_some() {
        if geom::on_chart(mx, mz) { BlockId::Crystal } else { BlockId::Limestone }
    } else {
        BlockId::VoidStone
    };
    ColumnSample { deposit_m: 0.0, deposit_bed_surface: crate::BlockId::Stone,
        height,
        surface,
        filler: BlockId::VoidStone,
        vegetation_density: 0.0,
        cave: Default::default(),
    }
}

fn uses_crimson_palace(version: u32) -> bool {
    version == engine_voxel::ROMANTIC_REALMS_GENERATOR || engine_voxel::is_integrated(version)
}

pub fn block(cfg: &WorldSampleConfig, p: IVec3) -> BlockId {
    let m = (p.as_vec3() + Vec3::splat(0.5)) * cfg.voxel_meters();
    let original = geom::block_at(m.x, m.y, m.z, cfg.voxel_meters(), &plan::of(cfg));
    if !uses_crimson_palace(cfg.generator_version) {
        return original;
    }
    if original != BlockId::Air {
        return crimson_reface(m, original);
    }
    // Keep headroom on the authored stair and bridge routes.
    let route = geom::shape_at(m.x, m.z).is_some_and(|s| {
        matches!(
            s.part,
            geom::APPROACH | geom::BRIDGE | geom::CHOIR_STAIR | geom::THRONE_STAIR | geom::CISTERN_STAIR
        ) && (s.floor..s.floor + 4.5).contains(&m.y)
    });
    if !route && let Some(b) = regalia(m) {
        return b;
    }
    original
}

/// Refaces the pale legacy limestone hall into imperial crimson porphyry,
/// dark basalt trim, and a gold-bordered scarlet processional carpet.
fn crimson_reface(m: Vec3, original: BlockId) -> BlockId {
    let Some(s) = geom::shape_at(m.x, m.z) else {
        return original;
    };
    let on_floor = (s.floor - 1.0..s.floor).contains(&m.y);
    if on_floor && original == BlockId::Limestone {
        // Grand scarlet processional runner along the main spine & side axes,
        // keeping the central Crystal chart strip intact.
        let main_spine = m.x.abs() < 2.2 && (2.0..98.0).contains(&m.z);
        let cross_spine = (m.z - 30.0).abs() < 2.0 && (-42.0..34.0).contains(&m.x);
        if main_spine {
            if m.x.abs() >= 1.75 {
                return BlockId::GoldBlock;
            }
            return BlockId::RedCap;
        }
        if cross_spine {
            if (m.z - 30.0).abs() >= 1.55 {
                return BlockId::GoldBlock;
            }
            return BlockId::RedCap;
        }
        // Checkered crimson porphyry & dark basalt court floor.
        let tile = ((m.x * 0.5).floor() as i32 + (m.z * 0.5).floor() as i32).rem_euclid(2);
        return if tile == 0 { BlockId::Hellstone } else { BlockId::Basalt };
    }
    match original {
        BlockId::Limestone => {
            // Alternating crimson porphyry masonry with dark basalt cornice bands.
            let h = m.y - s.floor;
            if h >= s.wall - 1.0 || h < 1.0 {
                BlockId::Basalt
            } else {
                BlockId::Hellstone
            }
        }
        BlockId::CopperBlock if s.part == geom::THRONE => {
            // Crimson porphyry throne sanctuary with gilded ribs and gold dais crown.
            let h = m.y - s.floor;
            if m.x.abs() < 1.3 && (93.0..97.0).contains(&m.z) {
                if h > 2.4 { BlockId::GoldBlock } else { BlockId::RedCap }
            } else if h >= s.wall - 1.2 || ((m.x + m.z) * 0.5).rem_euclid(4.0) < 0.7 {
                BlockId::GoldBlock
            } else {
                BlockId::Hellstone
            }
        }
        _ => original,
    }
}

fn regalia(m: Vec3) -> Option<BlockId> {
    let a = crate::romantic::Palette {
        stone: BlockId::Hellstone,
        shaft: BlockId::Basalt,
        trim: BlockId::GoldBlock,
        floor: BlockId::Hellstone,
    };
    // Receding, arcaded foundations make the precinct one hanging crimson citadel.
    // Higher terraces take precedence where their footprints overlap.
    for (cx, cz, hx, hz, top, bottom) in [
        (0.0, 94.0, 14.0, 12.0, 72.0, 48.0),
        (0.0, 68.0, 14.0, 12.0, 64.0, 48.0),
        (-40.0, 30.0, 14.0, 14.0, 48.0, 26.0),
        (37.0, 30.0, 13.0, 14.0, 32.0, 16.0),
        (0.0, 60.0, 24.0, 48.0, 48.0, 18.0),
    ] {
        if let Some(b) = terrace(m, Vec2::new(cx, cz), Vec2::new(hx, hz), top, bottom) {
            return Some(b);
        }
    }
    // Tall scarlet & gold banners suspended along the Court colonnade and Throne dais.
    if (19.0..39.0).contains(&m.z)
        && (12.2..13.2).contains(&m.x.abs())
        && (COURT_Y + 3.5..COURT_Y + 13.5).contains(&m.y)
    {
        let bay = (m.z - 19.0).rem_euclid(6.0);
        if bay < 2.2 {
            let h = m.y - (COURT_Y + 3.5);
            let taper = h < 1.2 && (bay - 1.1).abs() > h * 0.9;
            if !taper {
                return Some(if h > 9.3 || bay < 0.35 || bay > 1.85 {
                    BlockId::GoldBlock
                } else {
                    BlockId::RedCap
                });
            }
        }
    }
    // Flaming crimson-gold braziers flanking the portico approach and Choir stairs.
    for (bx, bz, base_y) in [
        (-3.0, 15.0, COURT_Y),
        (3.0, 15.0, COURT_Y),
        (-3.0, 41.0, COURT_Y),
        (3.0, 41.0, COURT_Y),
        (-6.0, 88.0, THRONE_Y),
        (6.0, 88.0, THRONE_Y),
    ] {
        let r = (m.x - bx).hypot(m.z - bz);
        let h = m.y - base_y;
        if r < 0.85 && (0.0..2.2).contains(&h) {
            return Some(if h > 1.75 { BlockId::GoldBlock } else { BlockId::Basalt });
        }
        if r < 0.55 && (2.2..3.0).contains(&h) {
            return Some(BlockId::Sunstone);
        }
    }
    if (16.0..42.0).contains(&m.z) && (14.0..22.0).contains(&m.x.abs()) {
        if (COURT_Y - 2.0..COURT_Y).contains(&m.y) {
            return Some(a.floor);
        }
        if let Some(b) = crate::romantic::arcade(
            Vec3::new(m.z - 29.0, m.y - COURT_Y, m.x.abs() - 19.0),
            13.0,
            24.0,
            12.0,
            a,
        ) {
            return Some(b);
        }
    }
    // An open monumental crimson portico frames the approach without closing the charted route.
    if let Some(b) = crate::romantic::arcade(
        Vec3::new(m.x, m.y - COURT_Y, m.z - 17.0),
        22.0,
        26.0,
        28.0,
        a,
    ) {
        return Some(b);
    }
    let q = m - Vec3::new(0.0, 90.0, 94.0);
    let radius = q.x.hypot(q.z);
    // A glowing ruby-windowed drum and gilded cornices give the throne crown its silhouette.
    if (-18.0..0.0).contains(&q.y) && (10.2..12.4).contains(&radius) {
        if m.x.abs() < 3.3 && m.z < 94.0 && m.y < 78.0 {
            return Some(BlockId::Air);
        }
        let pier = (q.z.atan2(q.x) * 8.0).sin().abs() < 0.34;
        if q.y < -8.0 || q.y > -2.0 || pier {
            return Some(if q.y > -1.0 { a.trim } else { a.stone });
        }
        // Backlit crimson-amber lancet windows between drum piers.
        if (10.8..11.6).contains(&radius) && (-7.5..-2.5).contains(&q.y) {
            return Some(if q.y > -4.0 { BlockId::Sunstone } else { BlockId::RedCap });
        }
    }
    if (-2.0..0.0).contains(&q.y) && (9.8..13.2).contains(&radius) {
        return Some(if q.y > -1.0 { a.trim } else { a.shaft });
    }
    let dome = (q.x / 12.0).powi(2) + (q.z / 12.0).powi(2) + (q.y / 15.0).powi(2);
    if q.y >= 0.0 && (0.79..1.0).contains(&dome) {
        let rib = (q.z.atan2(q.x) * 8.0).sin().abs() < 0.20;
        let band = q.y < 2.2 || (q.y > 7.0 && q.y < 8.5);
        return Some(if rib || band {
            BlockId::GoldBlock
        } else if q.y > 8.5 {
            BlockId::RedCap
        } else {
            BlockId::Hellstone
        });
    }
    if (15.0..20.5).contains(&q.y) && radius < (20.5 - q.y) * 0.32 {
        return Some(if q.y > 18.8 { BlockId::Sunstone } else { BlockId::GoldBlock });
    }
    None
}

fn terrace(m: Vec3, centre: Vec2, half: Vec2, top: f32, bottom: f32) -> Option<BlockId> {
    let p = m - Vec3::new(centre.x, bottom, centre.y);
    if p.x.abs() > half.x || p.z.abs() > half.y || m.y < bottom || m.y >= top {
        return None;
    }
    let a = crate::romantic::Palette {
        stone: BlockId::Basalt,
        shaft: BlockId::Hellstone,
        trim: BlockId::GoldBlock,
        floor: BlockId::Hellstone,
    };
    let height = top - bottom - 2.0;
    if p.y < 2.0 || m.y >= top - 2.0 {
        return Some(a.stone);
    }
    if let Some(b) = crate::romantic::arcade(
        Vec3::new(p.z, p.y, p.x.abs() - half.x + 1.5),
        half.y,
        height,
        14.0,
        a,
    ) {
        return Some(b);
    }
    if let Some(b) = crate::romantic::arcade(
        Vec3::new(p.x, p.y, p.z.abs() - half.y + 1.5),
        half.x,
        height,
        14.0,
        a,
    ) {
        return Some(b);
    }
    // Interior piers remain distinct, with deep shadow between them.
    if p.x.abs() < 1.6 && (p.z + 7.0).rem_euclid(14.0) < 3.0 {
        return Some(a.stone);
    }
    Some(BlockId::Air)
}

/// Bounds for the new precinct's foundations and crown. Floor-height samples
/// alone omit the low arcades and the finial at quarter-metre voxel scale.
pub fn structure_bounds(cfg: &WorldSampleConfig, lo: (i32, i32), hi: (i32, i32)) -> Option<(i32, i32)> {
    if cfg.world_type != WorldType::Hall || !uses_crimson_palace(cfg.generator_version) {
        return None;
    }
    let vm=cfg.voxel_meters();
    let min=Vec2::new(lo.0 as f32,lo.1 as f32)*vm;
    let max=Vec2::new((hi.0+1) as f32,(hi.1+1) as f32)*vm;
    let mut low=f32::INFINITY;
    let mut high=f32::NEG_INFINITY;
    for (left,right,front,back,bottom,top) in [
        (-24.0,24.0,12.0,108.0,18.0,78.0),
        (-54.0,-26.0,16.0,44.0,26.0,48.0),
        (24.0,50.0,16.0,44.0,16.0,32.0),
        (-14.0,14.0,80.0,108.0,48.0,110.0),
    ] {
        if min.x<=right && max.x>=left && min.y<=back && max.y>=front {
            low=low.min(bottom); high=high.max(top);
        }
    }
    (low<=high).then(|| (cfg.blocks_for_height(low),cfg.blocks_for_height(high)))
}

pub fn spawn(cfg: &WorldSampleConfig) -> Vec3 {
    let scale = cfg.voxel_meters();
    let x = (0.0 / scale).floor();
    let z = (4.0 / scale).floor();
    let h = column(cfg, x as i32, z as i32).height;
    Vec3::new(x + 0.5, h as f32 + 1.0, z + 0.5)
}

pub fn encounters(player: Vec3) -> Vec<(IVec3, Vec3, u32)> {
    [(FURNACE_SITE, Vec3::new(-40.0, COURT_Y, 30.0), FURNACE), (ASTRONOMER_SITE, Vec3::new(0.0, CHOIR_Y, 68.0), ASTRONOMER)]
        .into_iter()
        .filter(|(_, p, _)| (*p - player).length() < 72.0)
        .collect()
}

pub fn canonical_gate(cfg: &WorldSampleConfig) -> Vec3 {
    crate::hell_gate::center(cfg, Vec3::new(240.0, 0.0, -64.0))
}

pub fn departure_metres(cfg: &WorldSampleConfig) -> Vec3 {
    let gate = canonical_gate(cfg);
    let axis = crate::hell_gate::approach::road_axis(cfg, gate);
    let across = Vec2::new(-axis.y, axis.x);
    let flat = Vec2::new(gate.x, gate.z) + axis * 22.0 + across * 8.5;
    let cell = ((Vec3::new(flat.x, 0.0, flat.y)) / cfg.voxel_meters()).floor().as_ivec3();
    let hills = WorldSampleConfig { world_type: WorldType::Hills, ..*cfg };
    let ground = (crate::sample_column(&hills, cell.x, cell.z).height as f32 + 1.0) * cfg.voxel_meters();
    Vec3::new(flat.x, ground, flat.y)
}

pub fn departure_block(cfg: &WorldSampleConfig, gate: Vec3, p: IVec3, column: ColumnSample) -> Option<BlockId> {
    if cfg.generator_version < VERSION || cfg.world_type != WorldType::Hills {
        return None;
    }
    let canon = canonical_gate(cfg);
    if (gate.x - canon.x).abs() > 0.5 || (gate.z - canon.z).abs() > 0.5 {
        return None;
    }
    let axis = crate::hell_gate::approach::road_axis(cfg, gate);
    let across = Vec2::new(-axis.y, axis.x);
    let m = (p.as_vec3() + Vec3::splat(0.5)) * cfg.voxel_meters();
    let d = Vec2::new(m.x - gate.x, m.z - gate.z);
    let u = d.dot(axis);
    let w = d.dot(across);
    let ground = (column.height as f32 + 1.0) * cfg.voxel_meters();
    let interior = (u - 22.0).abs() < 1.15 && (w - 8.5).abs() < 1.15;
    let frame = (u - 22.0).abs() < 2.05 && (w - 8.5).abs() < 2.05;
    let path = (u - 22.0).abs() < 1.25 && (2.6..7.4).contains(&w);
    let slab = m.y >= ground - cfg.voxel_meters() && m.y < ground;
    let head = m.y >= ground && m.y < ground + 3.2;
    if interior || path {
        if slab {
            return Some(if interior && (u - 22.0).abs() < 0.5 && (w - 8.5).abs() < 0.5 { BlockId::Crystal } else { BlockId::Limestone });
        }
        if head {
            return Some(BlockId::Air);
        }
        return None;
    }
    if frame && slab {
        return Some(BlockId::Limestone);
    }
    if frame && m.y >= ground && m.y < ground + 3.6 {
        return Some(BlockId::CopperBlock);
    }
    None
}

fn near(feet: Vec3, at: Vec3) -> bool {
    let d = feet - at;
    d.x.hypot(d.z) < 1.2 && (-0.2..3.0).contains(&d.y)
}

pub fn standing(cfg: &WorldSampleConfig, feet: Vec3) -> Option<Chart> {
    if cfg.world_type == WorldType::Hills && cfg.generator_version >= VERSION && near(feet, departure_metres(cfg)) {
        return Some(Chart::Hall);
    }
    if cfg.world_type != WorldType::Hall {
        return None;
    }
    if near(feet, Vec3::new(0.0, COURT_Y, 2.0)) {
        return Some(Chart::Hills);
    }
    if near(feet, Vec3::new(-6.0, THRONE_Y, 94.0)) {
        return Some(Chart::Nether);
    }
    if near(feet, Vec3::new(6.0, THRONE_Y, 94.0)) {
        return Some(Chart::Manyfold);
    }
    None
}

/// Feet of an arch inside the Hall, in metres; mirrors `standing`. The Hills
/// arch is `departure_metres`, so `Chart::Hall` has none here.
pub fn arch_feet(chart: Chart) -> Option<Vec3> {
    match chart {
        Chart::Hills => Some(Vec3::new(0.0, COURT_Y, 2.0)),
        Chart::Nether => Some(Vec3::new(-6.0, THRONE_Y, 94.0)),
        Chart::Manyfold => Some(Vec3::new(6.0, THRONE_Y, 94.0)),
        Chart::Hall => None,
    }
}

pub fn arrival_voxels(cfg: &WorldSampleConfig, chart: Chart) -> Vec3 {
    let scale = cfg.voxel_meters();
    match chart {
        Chart::Hall => spawn(cfg),
        Chart::Hills => departure_metres(cfg) / scale,
        Chart::Nether => {
            let gate = canonical_gate(cfg);
            let base = crate::hell_gate::floor(cfg, gate);
            Vec3::new(gate.x, base, gate.z) / scale
        }
        Chart::Manyfold => {
            let maze = WorldSampleConfig { world_type: WorldType::Manyfold, ..*cfg };
            crate::manyfold::spawn(&maze)
        }
    }
}

pub fn ring_cells(cfg: &WorldSampleConfig) -> [IVec3; 8] {
    let scale = cfg.voxel_meters();
    let ring = plan::of(cfg).ring;
    let mut out = [IVec3::ZERO; 8];
    for (i, cell) in out.iter_mut().enumerate() {
        let a = i as f32 / 8.0 * std::f32::consts::TAU;
        let m = Vec3::new(a.cos() * ring, CHOIR_Y + 3.5, 68.0 + a.sin() * ring);
        *cell = (m / scale).floor().as_ivec3();
    }
    out
}

pub fn pillars(cfg: &WorldSampleConfig) -> [(f32, f32); 4] {
    plan::of(cfg).pillars
}
