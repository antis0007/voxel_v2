use super::Model;
use crate::mesh::LineVertex;
use crate::player::Player;
use crate::world::{
    BlockId, World,
    factory::{self, Kind, Node, quarry, transmission as grid},
};
use glam::{IVec3, Quat, Vec3};

const STEEL: [f32; 3] = [0.24, 0.32, 0.37];
const DARK: [f32; 3] = [0.105, 0.14, 0.17];
const COPPER: [f32; 3] = [0.53, 0.26, 0.12];
const LIVE: [f32; 3] = [0.29, 0.94, 0.84];
const OFFLINE: [f32; 3] = [0.95, 0.61, 0.24];
const REACH_M: f32 = 48.0;

fn metal(tier: u32) -> [f32; 3] {
    match tier {
        0 => COPPER,
        1 => [0.50, 0.58, 0.65],
        _ => [0.26, 0.69, 0.83],
    }
}

fn live(n: &Node) -> bool {
    n.enabled && n.status == "Live"
}

fn bar(mesh: &mut Model, a: Vec3, b: Vec3, width: f32, color: [f32; 3]) {
    wire(mesh, a, b, width, color, 0.0);
}

fn wire(mesh: &mut Model, a: Vec3, b: Vec3, width: f32, color: [f32; 3], glow: f32) {
    let delta = b - a;
    mesh.cuboid(
        (a + b) * 0.5,
        Vec3::new(width, delta.length() + width * 0.35, width),
        Quat::from_rotation_arc(Vec3::Y, delta.normalize()),
        color,
        glow,
    );
}

pub(super) fn draw_service(mesh: &mut Model, origin: Vec3, n: &Node) {
    let transformer = n.kind == crate::world::factory::Kind::ServiceTransformer;
    let size = if transformer { Vec3::new(0.92, 0.92, 0.92) } else { Vec3::new(0.65, 0.73, 0.65) };
    let center = origin + Vec3::new(0.5, 0.5, 0.5);
    let mut part = |at, extent, color, glow| mesh.cuboid(center + at, extent, Quat::IDENTITY, color, glow);
    let case = if transformer { [0.54, 0.63, 0.68] } else { [0.67, 0.72, 0.74] };
    let trim = [0.17, 0.25, 0.32];
    let (_, indicator) = crate::world::factory::residential::status(n);
    part(Vec3::ZERO, size, case, 0.0);
    part(Vec3::Y * (size.y * 0.44), Vec3::new(size.x + 0.04, 0.12, size.z + 0.04), trim, 0.0);
    part(Vec3::NEG_Y * 0.41, Vec3::new(size.x + 0.04, 0.14, size.z + 0.04), trim, 0.0);
    for direction in [Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::NEG_Z] {
        let cross = direction.cross(Vec3::Y).abs();
        let screen = direction * (size.x * 0.5 + 0.012) + Vec3::Y * 0.13;
        part(screen, cross * 0.42 + Vec3::Y * 0.20 + direction.abs() * 0.032, trim, 0.0);
        part(screen + direction * 0.021, cross * 0.31 + Vec3::Y * 0.105 + direction.abs() * 0.016,
            indicator, 0.42);
        if transformer {
            for y in [-0.08, -0.16, -0.24] {
                part(direction * 0.463 + Vec3::Y * y,
                    cross * 0.65 + Vec3::Y * 0.028 + direction.abs() * 0.022, trim, 0.0);
            }
        }
    }
}

pub(super) fn draw_tower(mesh: &mut Model, origin: Vec3, n: &Node, detailed: bool) {
    let base = origin + Vec3::new(0.5, 0.0, 0.5);
    mesh.cuboid(
        base + Vec3::Y * 0.23,
        Vec3::new(0.92, 0.46, 0.92),
        Quat::IDENTITY,
        DARK,
        0.0,
    );
    mesh.cuboid(
        base + Vec3::Y * 0.48,
        Vec3::new(0.72, 0.10, 0.72),
        Quat::IDENTITY,
        metal(n.kind.tower_tier().unwrap_or(0)),
        0.0,
    );
    if detailed {
        let corners = |y: f32, radius: f32| {
            [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
                .map(|(x, z)| base + Vec3::new(x * radius, y, z * radius))
        };
        let mut lower = corners(0.53, 0.34);
        for (y, radius) in [(1.85, 0.28), (3.17, 0.22), (4.49, 0.16)] {
            let upper = corners(y, radius);
            for i in 0..4 {
                let j = (i + 1) % 4;
                bar(mesh, lower[i], upper[i], 0.10, STEEL);
                bar(mesh, lower[i], upper[j], 0.055, DARK);
                bar(mesh, upper[i], upper[j], 0.075, STEEL);
            }
            lower = upper;
        }
    } else {
        mesh.cuboid(
            base + Vec3::Y * 2.48,
            Vec3::new(0.34, 4.0, 0.34),
            Quat::IDENTITY,
            STEEL,
            0.0,
        );
    }
    let arm = base + Vec3::Y * (grid::CROSSARM_Y_M - 0.25);
    mesh.cuboid(arm, Vec3::new(1.86, 0.13, 0.16), Quat::IDENTITY, STEEL, 0.0);
    mesh.cuboid(arm, Vec3::new(0.16, 0.13, 1.86), Quat::IDENTITY, STEEL, 0.0);
    mesh.cuboid(
        arm - Vec3::Y * 0.21,
        Vec3::new(0.35, 0.44, 0.35),
        Quat::IDENTITY,
        DARK,
        0.0,
    );
    for d in [Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::NEG_Z, Vec3::ZERO] {
        let insulator = arm + d * 0.73;
        for y in [0.09, 0.16] {
            mesh.cuboid(
                insulator + Vec3::Y * y,
                Vec3::new(0.16, 0.052, 0.16),
                Quat::IDENTITY,
                [0.57, 0.64, 0.57],
                0.0,
            );
        }
        let lamp = if !n.enabled {
            DARK
        } else if live(n) {
            LIVE
        } else {
            OFFLINE
        };
        mesh.cuboid(
            insulator + Vec3::Y * 0.23,
            Vec3::new(0.093, 0.10, 0.093),
            Quat::IDENTITY,
            lamp,
            if live(n) { 0.8 } else { 0.0 },
        );
    }
}

pub(super) fn draw_spans(mesh: &mut Model, world: &World, viewer: Vec3) {
    let scale = world.voxel_scale.meters();
    let goggles = world.inventory.electrician_goggles();
    for (a, b, reading) in world.factory.tower_spans() {
        let a = grid::mast(a.as_vec3() * scale);
        let b = grid::mast(b.as_vec3() * scale);
        let distance = viewer.distance_squared((a + b) * 0.5);
        if distance > 128.0 * 128.0 {
            continue;
        }
        let diagnostic = goggles && distance <= (REACH_M + grid::SPAN_M as f32 * 0.5).powi(2);
        let color = if diagnostic {
            reading.status().1
        } else {
            metal(reading.tier).map(|v| v * 0.62)
        };
        let glow = if diagnostic && reading.flow > 0 {
            1.15
        } else {
            0.0
        };
        let width = if diagnostic {
            0.104
        } else {
            0.065 + 0.008 * reading.tier as f32
        };
        for (a, b) in grid::segments(a, b) {
            wire(mesh, a, b, width, color, glow);
        }
    }
}

fn ray_segment(eye: Vec3, dir: Vec3, a: Vec3, b: Vec3, radius: f32) -> Option<f32> {
    let segment = b - a;
    let start = a - eye;
    let projection = dir.dot(segment);
    let denominator = segment.length_squared() - projection * projection;
    let t = if denominator > 1e-5 {
        ((start.dot(dir) * projection - start.dot(segment)) / denominator).clamp(0.0, 1.0)
    } else if projection < 0.0 {
        1.0
    } else {
        0.0
    };
    let point = start + segment * t;
    let distance = point.dot(dir);
    ((0.0..=REACH_M).contains(&distance)
        && (point - dir * distance).length_squared() <= radius * radius)
        .then_some(distance)
}

pub(crate) fn inspect(
    world: &World,
    eye: Vec3,
    dir: Vec3,
    hit: Option<IVec3>,
) -> Option<grid::Reading> {
    let scale = world.voxel_scale.meters();
    let size = factory::step(world);
    let mut nearest = None;
    for (a, b, mut reading) in world.factory.tower_spans() {
        let a = grid::mast(a.as_vec3() * scale);
        let b = grid::mast(b.as_vec3() * scale);
        if eye.distance_squared((a + b) * 0.5) > (REACH_M + grid::SPAN_M as f32 * 0.5).powi(2) {
            continue;
        }
        reading.length = reading.length.map(|cells| cells * scale);
        for (a, b) in grid::segments(a, b) {
            if let Some(distance) = ray_segment(eye, dir, a, b, 0.18)
                && nearest.is_none_or(|(best, _)| distance < best)
            {
                nearest = Some((distance, reading));
            }
        }
    }
    if let Some((distance, reading)) = nearest
        && crate::world::trace::resident_clear(world, eye, eye + dir * distance)
    {
        return Some(reading);
    }
    let pos = factory::anchor(hit?, size);
    let center = pos.as_vec3() * scale + Vec3::splat(0.5);
    let side = factory::DIRS
        .into_iter()
        .enumerate()
        .filter(|&(side, _)| world.factory.conduit_join(pos, side, size))
        .filter_map(|(side, d)| {
            ray_segment(
                eye,
                dir,
                center + d.as_vec3() * 0.14,
                center + d.as_vec3() * 0.5,
                0.14,
            )
            .map(|distance| (distance, side))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, side)| side);
    world.factory.conductor_reading(pos, side)
}

/// Coverage lines share the depth-tested selection pass. Alpha above one
/// selects the industrial grid treatment in the fragment shader.
fn line(out: &mut Vec<LineVertex>, a: Vec3, b: Vec3, color: [f32; 3], strength: f32) {
    let color = [color[0], color[1], color[2], 2.0 + strength];
    out.extend([a, b].map(|point| LineVertex {
        pos: point.to_array(),
        color,
    }));
}

fn coverage(out: &mut Vec<LineVertex>, origin: Vec3, size: i32, color: [f32; 3], strength: f32) {
    let r = (grid::COVER_XZ_M * size) as f32;
    let h = (grid::COVER_Y_M * size) as f32;
    let base = origin + Vec3::splat(size as f32 * 0.5);
    for y in [-h, 0.0, h] {
        let corners = [(-r, -r), (r, -r), (r, r), (-r, r)].map(|(x, z)| base + Vec3::new(x, y, z));
        for i in 0..4 {
            line(out, corners[i], corners[(i + 1) % 4], color, strength);
            if y == 0.0 {
                line(
                    out,
                    corners[i] - Vec3::Y * h,
                    corners[i] + Vec3::Y * h,
                    color,
                    strength,
                );
            }
        }
    }
    for i in [-4, -2, 0, 2, 4] {
        let offset = (i * size) as f32;
        line(
            out,
            base + Vec3::new(offset, h, -r),
            base + Vec3::new(offset, h, r),
            color,
            strength * 0.32,
        );
        line(
            out,
            base + Vec3::new(-r, h, offset),
            base + Vec3::new(r, h, offset),
            color,
            strength * 0.32,
        );
    }
}

fn quarry_outline(out: &mut Vec<LineVertex>, path: quarry::Path, size: i32) {
    let origin = path.origin.as_vec3() + Vec3::Y * (0.065 * size as f32);
    let extents = Vec3::new(path.width as f32, 0.0, path.length as f32);
    let square = matches!(path.shape, quarry::Shape::Rectangle | quarry::Shape::Face);
    let rim = |i: usize| {
        let unit = if !square {
            let angle = std::f32::consts::TAU * i as f32 / 40.0;
            Vec3::new(angle.cos() * 0.5 + 0.5, 0.0, angle.sin() * 0.5 + 0.5)
        } else {
            [Vec3::ZERO, Vec3::X, Vec3::X + Vec3::Z, Vec3::Z][i % 4]
        };
        origin + extents * unit
    };
    let count = if !square {
        40
    } else {
        4
    };
    // A face cut rises from the floor instead of dropping below it.
    let face = path.shape == quarry::Shape::Face;
    let drop = Vec3::Y * if face { -(path.depth as f32) } else { path.depth as f32 };
    for i in 0..count {
        let a = rim(i);
        let b = rim(i + 1);
        line(out, a, b, OFFLINE, 0.92);
        line(out, a - drop, b - drop, OFFLINE, 0.48);
        if i % (count / 4) == 0 {
            line(out, a, a - drop, OFFLINE, 0.58);
        }
    }
}

pub(crate) fn overlay(
    world: &World,
    player: &Player,
    hit: Option<(IVec3, IVec3)>,
    held: Option<BlockId>,
    out: &mut Vec<LineVertex>,
) -> Option<grid::Summary> {
    let size = factory::step(world);
    let aimed = hit.map(|(cell, _)| factory::anchor(cell, size));
    if let Some(p) = aimed
        && let Some(n) = world.factory.nodes.get(&p)
        && n.kind == Kind::Quarry
    {
        quarry_outline(out, quarry::Path::new(p, n, size), size);
    }
    if held == Some(BlockId::Quarry)
        && let Some((_, place)) = hit
    {
        let p = factory::anchor(place, size);
        if factory::foundation_clear(world, p, size, player) {
            quarry_outline(
                out,
                quarry::Path::placement_preview(p, size, player.pos),
                size,
            );
        }
    }
    let tower = held
        .and_then(Kind::from_block)
        .filter(|kind| kind.tower_tier().is_some());
    let inspecting = aimed
        .and_then(|p| world.factory.nodes.get(&p))
        .is_some_and(|n| n.kind.tower_tier().is_some());
    if tower.is_none() && !inspecting {
        return None;
    }
    let scale = world.voxel_scale.meters();
    let mut towers: Vec<_> = world
        .factory
        .nodes
        .iter()
        .filter_map(|(&p, n)| {
            let distance = (p.as_vec3() - player.pos).length_squared() * scale * scale;
            (n.kind.tower_tier().is_some() && distance < 50.0 * 50.0).then_some((distance, p, n))
        })
        .collect();
    towers.sort_unstable_by(|a, b| {
        a.0.total_cmp(&b.0)
            .then_with(|| a.1.to_array().cmp(&b.1.to_array()))
    });
    for &(_, p, n) in towers.iter().take(12) {
        let color = if live(n) {
            LIVE
        } else if n.enabled {
            OFFLINE
        } else {
            [0.54, 0.58, 0.66]
        };
        coverage(
            out,
            p.as_vec3(),
            size,
            color,
            if Some(p) == aimed { 0.86 } else { 0.50 },
        );
    }
    let p = factory::anchor(hit?.1, size);
    let tower = tower?;
    if !factory::foundation_clear(world, p, size, player) {
        return None;
    }
    let plan = grid::preview(world, p, tower);
    let color = plan.summary.grid.status().1;
    let mast = grid::mast(p.as_vec3() * scale);
    coverage(out, p.as_vec3(), size, color, 0.86);
    line(
        out,
        p.as_vec3() + Vec3::new(0.5, 0.0, 0.5) / scale,
        mast / scale,
        color,
        0.9,
    );
    let eye = player.eye(world.voxel_scale) * scale;
    // Keep the forecast visible on spans that already have opaque wires.
    let front = |point: Vec3| (point + (eye - point).normalize_or_zero() * 0.09) / scale;
    for &(a, b, reading) in &plan.spans {
        let [a, b] = [a, b].map(|q| grid::mast(q.as_vec3() * scale));
        for (a, b) in grid::segments(a, b) {
            line(out, front(a), front(b), reading.status().1, 0.98);
        }
    }
    if let Some(cell) = plan.obstruction {
        out.extend(crate::mesh::build_outline_vertices(
            cell,
            [1.0, 0.55, 0.16, 0.95],
            0.02 / scale,
        ));
    }
    Some(plan.summary)
}
