//! Generator 349: broad archipelagos with several landform families.
use super::*;
pub(super) const CELL: f32 = 192.0;
pub(super) fn island(cfg: &WorldSampleConfig, cell: (i32, i32)) -> Option<Island> {
    let h = |k| hash3(cell.0, k, cell.1, cfg.seed ^ 0x4152_4348);
    if cell != (0, 0) && h(0) < 0.20 {
        return None;
    }
    let home = cell == (0, 0);
    let form = if home { 0 } else { (h(1) * 6.0) as u8 };
    let radius = if home {
        78.0
    } else {
        46.0 + 82.0 * h(2).powf(0.7)
    };
    Some(Island {
        centre: if home {
            Vec2::ZERO
        } else {
            Vec2::new(
                (cell.0 as f32 + 0.2 + 0.6 * h(3)) * CELL,
                (cell.1 as f32 + 0.2 + 0.6 * h(4)) * CELL,
            )
        },
        top: if home {
            HOME_TOP_M
        } else {
            55.0 + 185.0 * h(5)
        },
        radius,
        keel: radius
            * match form {
                1 | 4 => 1.15,
                3 => 0.38,
                _ => 0.65,
            },
        biome: match form {
            1 | 4 => IslandBiome::Crags,
            0 | 5 => IslandBiome::Grove,
            _ => IslandBiome::Meadow,
        },
        detailed: true,
        form: form + 1,
    })
}
pub(super) fn relief(seed: u32, isle: &Island, x: f32, z: f32, d: f32) -> f32 {
    let q = (Vec2::new(x, z) - isle.centre) / isle.radius;
    let broad = value_noise2(x / 39.0, z / 39.0, seed ^ 0x5249_4447);
    let grain = value_noise2(x / 8.0, z / 8.0, seed ^ 0x4352_4147);
    let spine = (1.0 - (q.x + (q.y * 3.4).sin() * 0.22).abs()).max(0.0);
    let valley = (1.0 - ((q.y + 0.24 * q.x) / 0.15).abs()).max(0.0);
    let edge = (1.0 - d).max(0.0);
    let raw = match isle.form {
        2 => spine.powi(3) * 48.0 + (broad - 0.5) * 15.0 - valley * 12.0,
        3 => (broad - 0.4) * 18.0 + spine * 8.0 - valley * 7.0,
        4 => ((broad * 22.0 + spine * 12.0) / 5.0).floor() * 5.0 - valley * 12.0,
        5 => ((q.y * 4.2).sin().abs() * spine).powi(2) * 42.0 + (broad - 0.5) * 12.0,
        6 => ((d - 0.46) * 9.0).clamp(-1.0, 1.0) * 10.0 + (broad - 0.5) * 12.0,
        _ => (broad - 0.45) * 20.0 + spine * 7.0 - valley * 5.0,
    };
    let home_weight = if isle.centre == Vec2::ZERO {
        ((Vec2::new(x, z).length() - 9.0) / 22.0).clamp(0.0, 1.0)
            * ((Vec2::new(x, z).distance(Vec2::new(4.0, -19.0)) - 10.0) / 12.0).clamp(0.0, 1.0)
    } else {
        1.0
    };
    (raw + (grain - 0.5) * 3.0) * edge.sqrt() * home_weight
}
pub(super) fn distance(seed: u32, isle: &Island, x: f32, z: f32) -> f32 {
    let q = (Vec2::new(x, z) - isle.centre) / isle.radius;
    let angle = hash3(isle.centre.x as i32, 11, isle.centre.y as i32, seed) * std::f32::consts::TAU;
    let p = Vec2::new(
        q.x * angle.cos() - q.y * angle.sin(),
        q.x * angle.sin() + q.y * angle.cos(),
    );
    let warp = 0.87 + 0.23 * value_noise2(x / 28.0, z / 28.0, seed ^ ISLE);
    let base = (p * Vec2::new(0.78, 1.08)).length() / warp;
    if isle.form == 3 {
        base + 0.55 * (-((p - Vec2::new(0.7, 0.0)).length_squared()) * 5.0).exp()
    } else {
        base
    }
}
pub(super) fn arch_void(isle: &Island, m: Vec3, top: f32) -> bool {
    if isle.centre == Vec2::ZERO || !matches!(isle.form, 2 | 3 | 4 | 5) {
        return false;
    }
    let q = m - Vec3::new(isle.centre.x, isle.top, isle.centre.y);
    let along = if isle.form % 2 == 0 { q.x } else { q.z };
    let across = if isle.form % 2 == 0 { q.z } else { q.x };
    // A broad tunnel with a load-bearing roof and intact edge pillars.
    let opening = (across / (isle.radius * 0.19)).powi(2)
        + ((q.y + isle.keel * 0.24) / (isle.keel * 0.19)).powi(2);
    opening < 1.0 && along.abs() < isle.radius * 1.3 && m.y < top - 7.0
}
