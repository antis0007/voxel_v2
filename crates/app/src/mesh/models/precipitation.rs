//! Near-field weather geometry. The cloud pass supplies the distant curtains.
use super::Model;
use crate::mesh::PADDED_CHUNK_SIZE;
use crate::player::Player;
use crate::render::ChunkCache;
use crate::simulation::storms::{self, SNOW_BELOW_C};
use crate::world::{
    BlockId, CHUNK_SIZE, DayNightCycle, World, WorldType, chunk_coord_from_world_block,
};
use engine_core::hash::hash_u32;
use glam::{DVec2, IVec3, Vec3, Vec3Swizzles};

const TILE_M: f32 = 4.0;
const RADIUS_M: f32 = 16.0;
const COLUMN_M: f32 = 16.0;
const ROOF_SCAN_M: f32 = 24.0;
// A fixed exposure, independent of frame rate. Long enough that a drop is a
// stroke with a readable slant, as rain is hatched in a painting.
const SHUTTER_S: f32 = 1.0 / 32.0;
const RAIN_TAG: f32 = 7.0;

pub(super) fn draw(
    mesh: &mut Model,
    world: &World,
    player: &Player,
    day: &DayNightCycle,
    chunks: &ChunkCache,
) {
    if world.ca_view.is_some()
        || matches!(
            world.world_type,
            WorldType::Nether | WorldType::Manyfold | WorldType::Hall | WorldType::Realm(_)
        )
    {
        return;
    }

    let scale = world.voxel_scale.meters();
    let eye_voxels = player.precise_eye(world.voxel_scale);
    let eye = (eye_voxels * f64::from(scale)).as_vec3();
    let controls = day.cloud_controls();
    // Fade out at the upper edge of the distant precipitation volume.
    let ceiling =
        600.0 + (80.0 + 200.0 * controls.base_height.clamp(0.0, 1.0)) * 0.85 - 2.0 + 220.0;
    let altitude = ((ceiling - eye.y) / 40.0).clamp(0.0, 1.0);
    if altitude <= 0.0 {
        return;
    }
    // Rain is read per tile from the cloud field overhead, so a shower has an
    // edge you can walk out of and it stops where its bank stops.
    let planet = Some(world.sample_config());
    let rain_at = |xz: glam::Vec2| storms::local_precipitation(day, planet, xz);
    let reach = RADIUS_M + TILE_M;
    let nearby = [glam::Vec2::ZERO, glam::Vec2::X, -glam::Vec2::X, glam::Vec2::Y, -glam::Vec2::Y]
        .into_iter()
        .map(|offset| rain_at(eye.xz() + offset * reach))
        .fold(0.0, f32::max);
    if nearby <= 0.0 {
        return;
    }

    let cold = world
        .sandbox
        .cell(eye_voxels.floor().as_ivec3())
        .temperature
        < SNOW_BELOW_C;
    // Wind and drift come from the fixed-step air at the player (`Glide::wind`,
    // `Glide::drift_m`), so streaks slant with the real wind and the field
    // never jumps when the weather turns.
    let ground = &engine_content::climate::storm_dials().ground;
    let share = if cold { ground.snow_drift } else { ground.rain_drift } as f32;
    let air = player.glide.wind;
    let wind = Vec3::new(air.x, 0.0, air.z) * share;
    let time = world.adventure.time;
    let drift = glam::DVec3::new(player.glide.drift_m.x, 0.0, player.glide.drift_m.y) * f64::from(share);
    let grid_eye = eye_voxels * f64::from(scale) - drift;
    let tile = (DVec2::new(grid_eye.x, grid_eye.z) / f64::from(TILE_M))
        .floor()
        .as_ivec2();
    let scan = (ROOF_SCAN_M / scale).ceil() as i32;
    let inv_scale = scale.recip();

    // Hash fixed world tiles so particles keep their paths as the camera moves.
    let previous_alpha = mesh.alpha;
    for z in tile.y - 5..=tile.y + 5 {
        for x in tile.x - 5..=tile.x + 5 {
            let seed = hash_u32(world.seed ^ hash_u32(x as u32) ^ (z as u32).rotate_left(16));
            let amount = rain_at(glam::Vec2::new(
                ((f64::from(x) + 0.5) * f64::from(TILE_M) + drift.x) as f32,
                ((f64::from(z) + 0.5) * f64::from(TILE_M) + drift.z) as f32,
            ));
            if amount <= 0.0 {
                continue;
            }
            if !cold {
                draw_impact(mesh, chunks, eye, wind, time, seed, x, z, drift, amount * altitude, scale, scan);
            }
            // Rain has to read as a hatched sheet across the view, not a few
            // stray dashes: thirty strokes to a tile at full strength.
            let count = if cold { 4 } else { 30 };
            for i in 0..count {
                let seed = hash_u32(seed ^ i);
                let density = ((amount - unit(seed)) * 6.0).clamp(0.0, 1.0);
                if density <= 0.0 {
                    continue;
                }
                // Bias toward small drops; large storm drops remain uncommon.
                let size_sample = unit(seed ^ 1);
                let diameter_mm = 0.6 + 3.2 * size_sample * size_sample;
                let speed = if cold {
                    0.65 + unit(seed ^ 1) * 0.75
                } else {
                    9.65 - 10.3 * (-0.6 * diameter_mm).exp()
                };
                let fall =
                    f64::from(unit(seed ^ 2) * COLUMN_M) - f64::from(time) * f64::from(speed);
                let y = eye.y
                    + (fall - f64::from(eye.y) + f64::from(COLUMN_M * 0.5))
                        .rem_euclid(f64::from(COLUMN_M)) as f32
                    - COLUMN_M * 0.5;
                let vertical_fade = ((COLUMN_M * 0.5 - (y - eye.y).abs()) / 2.0).clamp(0.0, 1.0);
                if vertical_fade <= 0.01 {
                    continue;
                }
                let sway = if cold {
                    let phase = time * 2.0 + unit(seed ^ 3) * std::f32::consts::TAU;
                    Vec3::new(phase.sin(), 0.0, (phase * 0.75).cos()) * 0.32
                } else {
                    Vec3::ZERO
                };
                let pos = Vec3::new(
                    ((f64::from(x) + f64::from(unit(seed ^ 4))) * f64::from(TILE_M) + drift.x)
                        as f32,
                    y,
                    ((f64::from(z) + f64::from(unit(seed ^ 5))) * f64::from(TILE_M) + drift.z)
                        as f32,
                ) + sway;
                let to_eye = eye - pos;
                let distance_squared = to_eye.length_squared();
                if !(0.25..RADIUS_M * RADIUS_M).contains(&distance_squared) {
                    continue;
                }
                let distance = distance_squared.sqrt();
                let fade = ((RADIUS_M - distance) / 4.0).clamp(0.0, 1.0)
                    * vertical_fade
                    * ((distance - 0.5) / 1.2).clamp(0.0, 1.0)
                    * density
                    * altitude;
                if fade <= 0.01 || !exposed(chunks, (pos * inv_scale).floor().as_ivec3(), scan) {
                    continue;
                }

                let facing = to_eye / distance;
                if cold {
                    let radius = 0.023 + unit(seed ^ 6) * 0.027;
                    let right = Vec3::Y.cross(facing).try_normalize().unwrap_or(Vec3::X);
                    let up = facing.cross(right) * radius;
                    let side = right * radius;
                    let color = [0.82, 0.89, 0.96];
                    mesh.alpha = 0.88 * fade;
                    mesh.triangle([pos + up, pos - side, pos + side], facing, color, 0.16);
                    mesh.triangle([pos - up, pos + side, pos - side], facing, color, 0.16);
                } else {
                    // The streak lies along the drop's own path through the
                    // world: the same wind that carries `drift` and the same
                    // fall speed that moves `y`. Subtracting `player.vel` for
                    // camera blur slanted streaks by a velocity the drops do
                    // not have (it is a local-frame value on planets), so
                    // sideways streaks fell straight down.
                    let velocity = wind - Vec3::Y * speed;
                    let axis = -velocity * (SHUTTER_S * 0.5);
                    let side_direction = axis.cross(facing).try_normalize().unwrap_or_else(|| {
                        Vec3::Y.cross(facing).try_normalize().unwrap_or(Vec3::X)
                    });
                    let radius = diameter_mm * 0.0005;
                    // Conservative raster support for subpixel drops; compensate
                    // coverage so widening does not make distant rain opaque.
                    // A stroke is at least a pixel and a half wide. Narrower, the
                    // coverage dither broke it into a few stray dots.
                    let support = radius.max(distance * 0.0011);
                    let coverage = fade * (radius / support).max(0.34) * 0.95;
                    rain_quad(mesh, pos, axis, side_direction * support, facing, coverage);

                }
            }
        }
    }
    mesh.alpha = previous_alpha;
}

// surface.y=7 reserves the weather profile; normal.xy carries its UV.
// The vertex shader reconstructs the facing normal, preserving the vertex ABI.
fn rain_quad(mesh: &mut Model, pos: Vec3, axis: Vec3, side: Vec3, facing: Vec3, coverage: f32) {
    let corners = [pos + axis - side, pos - axis - side, pos - axis + side, pos + axis + side];
    let uv = [[-1.0, -1.0, 0.0], [-1.0, 1.0, 0.0], [1.0, 1.0, 0.0], [1.0, -1.0, 0.0]];
    for mut ids in [[0, 1, 2], [0, 2, 3]] {
        if (corners[ids[1]] - corners[ids[0]]).cross(corners[ids[2]] - corners[ids[0]]).dot(facing) < 0.0 {
            ids.swap(1, 2);
        }
        for i in ids {
            mesh.vertices.push(crate::mesh::Vertex3 {
                pos: (corners[i] / mesh.scale).to_array(),
                normal: uv[i],
                color: [0.92, 0.95, 0.98],
                surface: [-coverage.clamp(0.0, 0.98), RAIN_TAG, 40.0, 0.0],
                ao_strength: 1.0,
            });
        }
    }
}

// Bounded representative impacts share the precipitation amount and wind.
// Only loaded, exposed collision surfaces can emit splashes; no floating plane.
#[allow(clippy::too_many_arguments)]
fn draw_impact(mesh: &mut Model, chunks: &ChunkCache, eye: Vec3, wind: Vec3,
    time: f32, seed: u32, x: i32, z: i32, drift: glam::DVec3, amount: f32, scale: f32, scan: i32,
) {
    let period = 0.45 + unit(seed ^ 71) * 0.75;
    let age = (time + unit(seed ^ 72) * period).rem_euclid(period);
    if age > 0.16 || unit(seed ^ 73) > amount { return; }
    // Backtrack to impact time so a splash stays on the ground as wind moves.
    let hit_x = ((f64::from(x) + f64::from(unit(seed ^ 74))) * f64::from(TILE_M) + drift.x) as f32 - wind.x * age;
    let hit_z = ((f64::from(z) + f64::from(unit(seed ^ 75))) * f64::from(TILE_M) + drift.z) as f32 - wind.z * age;
    if (Vec3::new(hit_x, eye.y, hit_z) - eye).length_squared() > 100.0 { return; }
    let mut cell = (Vec3::new(hit_x, eye.y + 6.0, hit_z) / scale).floor().as_ivec3();
    let bottom = ((eye.y - 8.0) / scale).floor() as i32;
    // Cap work even at the smallest voxel scale.
    for _ in 0..128 {
        if cell.y < bottom { break; }
        let Some(chunk) = chunks.cpu_chunks.get(&chunk_coord_from_world_block(cell)) else { break; };
        let block = chunk.get_world(cell);
        if block.is_solid() || matches!(block, BlockId::Water) {
            if !exposed(chunks, cell + IVec3::Y, scan) { break; }
            // Water's partial fill is handled by the water shader's ripples.
            if matches!(block, BlockId::Water | BlockId::Lava) { break; }
            let origin = Vec3::new(hit_x, (cell.y + 1) as f32 * scale + 0.008, hit_z);
            // What the drop lands on decides what comes back up. Stone and
            // timber throw a crown of droplets; packed earth and sand throw a
            // low spatter; turf, leaves, mud and snow swallow the drop.
            let (droplets, rise, spread, strength) = match block {
                BlockId::Grass | BlockId::SnowGrass | BlockId::SnowLayer | BlockId::Mud => (1, 0.35, 0.18, 0.22),
                block if block.is_leaf_cutout() => (1, 0.30, 0.30, 0.25),
                BlockId::Dirt | BlockId::Sand | BlockId::Clay | BlockId::Gravel => (2, 0.55, 0.42, 0.34),
                _ => (5, 1.15, 0.55, 0.55),
            };
            for i in 0..droplets {
                let angle = unit(seed ^ (81 + i)) * std::f32::consts::TAU;
                let out = spread * (0.6 + 0.4 * unit(seed ^ (91 + i)));
                let launch = Vec3::new(angle.cos() * out, rise * (0.7 + 0.3 * unit(seed ^ (97 + i))), angle.sin() * out);
                let pos = origin + launch * age - Vec3::Y * (4.905 * age * age);
                if pos.y < origin.y { continue; }
                let facing = (eye - pos).normalize_or_zero();
                let axis = -(launch - Vec3::Y * (9.81 * age)) * 0.008;
                let side = axis.cross(facing).normalize_or_zero() * 0.002;
                rain_quad(mesh, pos, axis, side, facing, (1.0 - age / 0.16) * amount * strength);
            }
            break;
        }
        cell.y -= 1;
    }
}

fn unit(seed: u32) -> f32 {
    (hash_u32(seed) >> 8) as f32 / 16_777_216.0
}

fn exposed(chunks: &ChunkCache, mut p: IVec3, scan: i32) -> bool {
    let coord = chunk_coord_from_world_block(p);
    let Some(source) = chunks.cpu_chunks.get(&coord) else {
        return false;
    };
    let local = p - source.meta_without_blocks().origin();
    let column = (local.z * PADDED_CHUNK_SIZE + local.x) as usize;
    // Generated terrain can cover a cave even when the chunks above are absent.
    if source.meta_without_blocks()
        .sky_ceiling
        .get(column)
        .is_some_and(|&roof| roof >= p.y)
    {
        return false;
    }
    // Check streamed blocks too, including transparent roofs and water.
    let top = p.y + scan;
    while p.y <= top {
        let coord = chunk_coord_from_world_block(p);
        let end = ((coord.y + 1) * CHUNK_SIZE).min(top + 1);
        if let Some(source) = chunks.cpu_chunks.get(&coord) {
            let roof = source.weather_roof(p);
            if (p.y..end).contains(&roof) {
                return false;
            }
            // A roof above the scan limit can hide another roof inside it.
            while roof >= end && p.y < end {
                let block = source.get_world(p);
                if block.is_solid() || matches!(block, BlockId::Water | BlockId::Lava) {
                    return false;
                }
                p.y += 1;
            }
        }
        p.y = end;
    }
    true
}
