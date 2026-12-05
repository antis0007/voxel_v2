//! Prepared branching trees: placement and geometry share the same island floor.
use super::*;
#[derive(Clone, Copy)]
struct Limb {
    a: Vec3,
    b: Vec3,
    r: f32,
}
#[derive(Clone, Copy)]
struct Crown {
    c: Vec3,
    r: Vec3,
}
pub(super) struct TreeColumn {
    root: Vec3,
    height: f32,
    radius: f32,
    limbs: [Limb; 5],
    crowns: [Crown; 5],
    pine: bool,
    seed: u32,
    vm: f32,
}
impl TreeColumn {
    pub(super) fn block(&self, p: Vec3) -> Option<BlockId> {
        let h = p.y - self.root.y;
        if h < -0.6 || h > self.height + 8.0 {
            return None;
        }
        let q = p - self.root;
        let taper = (1.0 - h / self.height * 0.78).max(0.2);
        let foot = (1.0 - h / 3.0).max(0.0) * 0.65;
        let trunk_top = self.height * if self.pine { 0.93 } else { 0.76 };
        if h < trunk_top
            && Vec2::new(q.x, q.z).length() < (self.radius * taper + foot).max(self.vm * 0.50)
        {
            return Some(BlockId::Log);
        }
        for limb in &self.limbs {
            let v = limb.b - limb.a;
            let t = ((p - limb.a).dot(v) / v.length_squared()).clamp(0.0, 1.0);
            if p.distance(limb.a + v * t) < (limb.r * (1.0 - t * 0.65)).max(self.vm * 0.50) {
                return Some(BlockId::Log);
            }
        }
        for crown in &self.crowns {
            let q = (p - crown.c) / crown.r;
            let d = q.length_squared();
            if d < 1.0 {
                // Clustered edges, not an independent random hole per voxel.
                if d < 0.65 || value_noise3(p.x * 0.65, p.y * 0.65, p.z * 0.65, self.seed) > 0.30 {
                    return Some(if self.pine {
                        BlockId::PineLeaves
                    } else {
                        BlockId::Leaves
                    });
                }
            }
        }
        None
    }
}
pub(super) fn column(
    cfg: &WorldSampleConfig,
    x: f32,
    z: f32,
    islands: &[Option<(Island, f32, f32)>; 25],
) -> Vec<TreeColumn> {
    let cell = 18.0;
    let ix = (x / cell).floor() as i32;
    let iz = (z / cell).floor() as i32;
    let mut result = Vec::new();
    for dz in -1..=1 {
        for dx in -1..=1 {
            let (tx, tz) = (ix + dx, iz + dz);
            let h = |k| hash3(tx, k, tz, cfg.seed ^ TREE);
            let root = Vec2::new(
                (tx as f32 + 0.2 + h(1) * 0.6) * cell,
                (tz as f32 + 0.2 + h(2) * 0.6) * cell,
            );
            if root.distance(Vec2::new(x, z)) > 16.0
                || root.length() < 10.0
                || root.distance(Vec2::new(4.0, -19.0)) < 13.0
            {
                continue;
            }
            let mut support = None;
            for (isle, _, _) in islands.iter().flatten() {
                let d = sculpted_distance(cfg.seed, isle, root.x, root.y, true);
                if d > 0.87 {
                    continue;
                }
                let y = surface(cfg.seed, isle, root.x, root.y, d);
                if support.is_none_or(|(_, top)| y > top) {
                    support = Some((isle, y));
                }
            }
            let Some((isle, base)) = support else {
                continue;
            };
            let density = match isle.biome {
                IslandBiome::Grove => 0.87,
                IslandBiome::Crags => 0.29,
                _ => 0.43,
            };
            let patch = value_noise2(root.x / 55.0, root.y / 55.0, cfg.seed ^ 0x574f_4f44);
            if h(0) > density * (0.55 + patch * 0.65) {
                continue;
            }
            let d = sculpted_distance(cfg.seed, isle, root.x + 3.0, root.y + 3.0, true);
            if (surface(cfg.seed, isle, root.x + 3.0, root.y + 3.0, d) - base).abs() > 4.2 {
                continue;
            }
            let pine = isle.biome == IslandBiome::Crags || h(7) > 0.84;
            let young = h(8) < 0.13;
            let height = if young {
                7.0 + h(3) * 5.0
            } else {
                14.0 + h(3) * 13.0
            };
            let radius = if young { 0.5 } else { 0.65 + h(4) * 0.6 };
            let origin = Vec3::new(root.x, base, root.y);
            let crowns = std::array::from_fn(|i| {
                let angle = h(6) * std::f32::consts::TAU + i as f32 * 2.39996;
                let k = i as f32;
                let rise = if pine {
                    0.38 + k * 0.13
                } else {
                    0.59 + k * 0.075
                };
                let reach = if pine {
                    0.4
                } else {
                    (1.8 + h(10 + i as i32) * 3.8) * (height / 20.0)
                };
                let width = if pine {
                    (5.8 - k * 0.85) * (height / 22.0)
                } else {
                    (3.4 + h(20 + i as i32) * 1.8) * (height / 21.0)
                };
                Crown {
                    c: origin + Vec3::new(angle.cos() * reach, height * rise, angle.sin() * reach),
                    r: Vec3::new(width, width * if pine { 0.62 } else { 0.80 }, width * 0.91),
                }
            });
            let limbs = std::array::from_fn(|i| Limb {
                a: origin + Vec3::Y * height * (0.30 + i as f32 * 0.08),
                b: crowns[i].c,
                r: radius * 0.62,
            });
            result.push(TreeColumn {
                root: origin,
                height,
                radius,
                limbs,
                crowns,
                pine,
                seed: cfg.seed ^ tx as u32 ^ tz as u32,
                vm: cfg.voxel_meters(),
            });
        }
    }
    result
}
