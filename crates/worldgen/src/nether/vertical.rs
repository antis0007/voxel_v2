//! Generator 350: four porous strata, suspended vaults and rare spiral spines.
//! XZ preparation is cached for each voxel column; empty air does no 3-D noise work.
use super::*;
use glam::{Vec2, Vec3};
use std::cell::RefCell;
const CELL: f32 = 104.0;
const LEVELS: [f32; 4] = [83.0, 164.0, 248.0, 340.0];
#[derive(Clone, Copy)]
struct Shelf {
    centre: Vec2,
    top: f32,
    radius: f32,
    depth: f32,
    style: u8,
    layer: u32,
}
fn shelf(seed: u32, x: i32, z: i32, layer: u32, romantic: bool) -> Option<Shelf> {
    let h = |k| hash3(x, k + layer as i32 * 31, z, seed ^ 0x5641_554c);
    if h(0) < if romantic && layer >= 2 { 0.40 } else { 0.16 } {
        return None;
    }
    Some(Shelf {
        centre: Vec2::new(
            (x as f32 + 0.18 + h(1) * 0.64) * CELL,
            (z as f32 + 0.18 + h(2) * 0.64) * CELL,
        ),
        top: LEVELS.get(layer as usize)? + (h(3) - 0.5) * 36.0,
        radius: 30.0 + h(4) * 39.0,
        depth: 16.0 + h(5) * 30.0,
        style: (h(6) * 4.0) as u8,
        layer,
    })
}
struct Section {
    top: f32,
    bottom: f32,
    centre: Vec2,
    d: f32,
    style: u8,
    layer: u32,
}
struct Column {
    x: f32,
    z: f32,
    seed: u32,
    sections: Vec<Section>,
    spine: Option<(f32, f32)>,
}
impl Column {
    fn new(cfg: &WorldSampleConfig, x: f32, z: f32) -> Self {
        let ix = (x / CELL).floor() as i32;
        let iz = (z / CELL).floor() as i32;
        let mut sections = Vec::new();
        for layer in 0..4 {
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let Some(s) = shelf(cfg.seed, ix + dx, iz + dz, layer, cfg.generator_version == engine_voxel::ROMANTIC_REALMS_GENERATOR) else {
                        continue;
                    };
                    // The arrival refuge remains open, with the overhead world visible
                    // beyond its rim rather than a new solid roof over the gate.
                    if x.hypot(z) < 22.0 {
                        continue;
                    }
                    let q = Vec2::new(x, z) - s.centre;
                    let warp = 0.86
                        + 0.25 * value_noise2(x / 18.0, z / 18.0, cfg.seed ^ 0x5249_4253 ^ layer);
                    let angle = hash3(
                        (s.centre.x / CELL) as i32,
                        19,
                        (s.centre.y / CELL) as i32,
                        cfg.seed ^ layer,
                    ) * std::f32::consts::TAU;
                    let r = Vec2::new(
                        q.x * angle.cos() - q.y * angle.sin(),
                        q.x * angle.sin() + q.y * angle.cos(),
                    );
                    let p = r * Vec2::new(
                        if s.style == 1 { 0.70 } else { 1.0 },
                        if s.style == 1 { 1.18 } else { 0.88 },
                    );
                    let cleft = (1.0 - (r.y / s.radius * 5.0 + (r.x / 23.0).sin()).abs()).max(0.0)
                        * (r.x / s.radius + 0.18).clamp(0.0, 1.0);
                    let d = (p.length() / (s.radius * warp) + cleft * 0.65).max(0.0);
                    if d >= 1.0 {
                        continue;
                    }
                    let grain = value_noise2(x / 15.0, z / 15.0, cfg.seed ^ layer ^ 0x4352_5553);
                    let ridge = (1.0 - (r.y / s.radius + (r.x / 31.0).sin() * 0.28).abs()).max(0.0);
                    let top = s.top
                        + (1.0 - d) * 6.0
                        + (grain - 0.5) * 12.0
                        + if s.style == 1 {
                            ridge.powi(3) * 18.0
                        } else {
                            0.0
                        };
                    let bottom = s.top
                        - s.depth * (1.0 - d * d).max(0.0).powf(0.48)
                        - (value_noise2(x / 11.0, z / 11.0, cfg.seed ^ layer ^ 0x5445_4554) - 0.5)
                            * 12.0;
                    sections.push(Section {
                        top,
                        bottom,
                        centre: s.centre,
                        d,
                        style: s.style,
                        layer: s.layer,
                    });
                }
            }
        }
        let mut spine = None;
        for dz in -1..=1 {
            for dx in -1..=1 {
                let (a, b) = (ix + dx, iz + dz);
                if hash3(a, 67, b, cfg.seed) < 0.79 {
                    continue;
                }
                let root = Vec2::new((a as f32 + 0.5) * CELL, (b as f32 + 0.5) * CELL);
                if root.length() < 50.0 {
                    continue;
                }
                let q = Vec2::new(x, z) - root;
                let r = q.length();
                if r < 14.0 {
                    spine = Some((r, q.y.atan2(q.x) / std::f32::consts::TAU));
                }
            }
        }
        Self {
            x,
            z,
            seed: cfg.seed,
            sections,
            spine,
        }
    }
    fn block(&self, y: f32) -> Option<BlockId> {
        if let Some((r, angle)) = self.spine
            && (36.0..365.0).contains(&y)
        {
            let rib = if r < 6.5 && r > 2.2 {
                Some(BlockId::Basalt)
            } else {
                None
            };
            let tread = (y - angle * 24.0).rem_euclid(24.0);
            if r >= 5.8 && tread < 1.35 {
                return Some(BlockId::WeatheredBricks);
            }
            // Open windows expose the stair and the hollow central shaft.
            if let Some(b) = rib
                && !(r > 4.5 && (y / 11.0).fract() > 0.65)
            {
                return Some(b);
            }
        }
        for s in &self.sections {
            if y < s.bottom || y > s.top + 1.5 {
                continue;
            }
            let depth = s.top - y;
            if depth < 0.0 {
                // Sparse readable silhouettes and light sources on the shelves.
                let h = hash3(
                    self.x.floor() as i32,
                    s.layer as i32,
                    self.z.floor() as i32,
                    self.seed,
                );
                if h > 0.9993 && s.d < 0.80 {
                    return Some(BlockId::Crystal);
                }
                continue;
            }
            let q = Vec2::new(self.x, self.z) - s.centre;
            let porous = value_noise3(
                self.x / 17.0,
                y / 12.0,
                self.z / 17.0,
                self.seed ^ 0x504f_5245,
            );
            let vein = value_noise3(self.x / 7.0, y / 9.0, self.z / 7.0, self.seed ^ 0x5249_4654);
            // Interconnected chambers: room floors survive, side passages open
            // onto cliff faces, occasional shafts expose the stratum below.
            // Anchor floors to the stratum, never the curved underside.
            let floor = (y - LEVELS[s.layer as usize]).rem_euclid(13.0);
            let room = q.x.rem_euclid(22.0) - 11.0;
            let hall = q.y.rem_euclid(22.0) - 11.0;
            let vault = s.style == 2
                && depth > 4.0
                && floor > 2.0
                && floor < 10.0
                && ((room.abs() < 7.5 && hall.abs() < 7.5) || room.abs() < 2.3 || hall.abs() < 2.3);
            let shaft = s.style == 3
                && value_noise2(self.x / 14.0, self.z / 14.0, self.seed ^ 0x5348_4146) > 0.56;
            let hole = shaft || porous > 0.54 && vein > 0.38 && (depth > 2.0 || s.style == 3);
            if vault || hole {
                continue;
            }
            if depth < 1.5 {
                return Some(match s.layer {
                    0 => BlockId::FungalSoil,
                    1 => BlockId::Ash,
                    2 => BlockId::Basalt,
                    _ => BlockId::Hellstone,
                });
            }
            if s.style == 2 && floor < 2.1 {
                return Some(BlockId::WeatheredBricks);
            }
            if vein > 0.87 && depth > 3.0 {
                return Some(BlockId::Crystal);
            }
            return Some(
                if (y + self.x * 0.10 - self.z * 0.06).rem_euclid(9.0) < 1.4 || s.layer == 2 {
                    BlockId::Basalt
                } else {
                    BlockId::Hellstone
                },
            );
        }
        None
    }
}
thread_local! {static LAST:RefCell<Option<(WorldSampleConfig,i32,i32,Column)>>=const{RefCell::new(None)};}
pub(super) fn block(cfg: &WorldSampleConfig, p: IVec3) -> Option<BlockId> {
    if !matches!(cfg.generator_version, engine_voxel::HELL_VERTICAL_GENERATOR | engine_voxel::ROMANTIC_REALMS_GENERATOR) {
        return None;
    }
    let vm = cfg.voxel_meters();
    LAST.with_borrow_mut(|last| {
        if last
            .as_ref()
            .is_none_or(|(c, x, z, _)| c != cfg || *x != p.x || *z != p.z)
        {
            *last = Some((
                *cfg,
                p.x,
                p.z,
                Column::new(cfg, (p.x as f32 + 0.5) * vm, (p.z as f32 + 0.5) * vm),
            ));
        }
        last.as_ref()?.3.block((p.y as f32 + 0.5) * vm)
    })
}
/// Conservative interval includes spines, roofs, shelf relief and crystal caps.
pub fn bounds(cfg: &WorldSampleConfig, lo: (i32, i32), hi: (i32, i32)) -> Option<(i32, i32)> {
    if cfg.world_type != WorldType::Nether || !matches!(cfg.generator_version, engine_voxel::HELL_VERTICAL_GENERATOR | engine_voxel::ROMANTIC_REALMS_GENERATOR) {
        return None;
    }
    let vm = cfg.voxel_meters();
    let min = Vec2::new(lo.0 as f32, lo.1 as f32) * vm;
    let max = Vec2::new((hi.0 + 1) as f32, (hi.1 + 1) as f32) * vm;
    let a = (min / CELL).floor().as_ivec2();
    let b = (max / CELL).floor().as_ivec2();
    let mut top = 0.0_f32;
    for layer in 0..4 {
        for z in a.y - 1..=b.y + 1 {
            for x in a.x - 1..=b.x + 1 {
                if let Some(s) = shelf(cfg.seed, x, z, layer, cfg.generator_version == engine_voxel::ROMANTIC_REALMS_GENERATOR)
                    && s.centre.distance(s.centre.clamp(min, max)) < s.radius * 1.65
                {
                    top = top.max(s.top + 32.0);
                }
                let root = Vec2::new((x as f32 + 0.5) * CELL, (z as f32 + 0.5) * CELL);
                if hash3(x, 67, z, cfg.seed) >= 0.79 && root.distance(root.clamp(min, max)) < 14.0 {
                    top = top.max(365.0);
                }
            }
        }
    }
    let palace = super::palace::bounds(cfg, min, max);
    if let Some((_, roof)) = palace { top = top.max(roof); }
    (top > 0.0).then_some((cfg.blocks_for_height(palace.map_or(24.0, |(lo,_)| lo.min(24.0))), cfg.blocks_for_height(top)))
}
