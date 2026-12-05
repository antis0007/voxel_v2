//! The layer between the turf and the crowns: saplings and low shrubs in the
//! light gaps, and fallen logs and stumps where wood is shed. Shapes follow
//! forest-floor photographs: nothing is evenly spaced, deadwood lies where it fell and carries moss on its upper
//! side, and young growth gathers at crown margins where light reaches.
//! Every form is owned by one supporting column, like the rest of the cover.
use super::{
    B, ChunkMesh, Column, Detail, GeneratedChunk, IVec3, Kind, TUFT_KIND, Vec3,
    Vertex3, detritus, plant_anchor, rehash,
};
use std::f32::consts::TAU;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Form {
    Sapling,
    Log,
    Stump,
}

const LEAVES: usize = 10;
const LOG_SIDES: usize = 8;
const STUMP_SIDES: usize = 6;
const FLARES: usize = 3;

impl Form {
    pub(super) fn vertices(self) -> usize {
        match self {
            Self::Sapling => 4 * 4 + LEAVES * 4,
            Self::Log => (2 * LOG_SIDES + 6) * 4,
            Self::Stump => (STUMP_SIDES + 2 + FLARES * 2) * 4,
        }
    }
    pub(super) fn indices(self) -> usize {
        match self {
            Self::Sapling => 4 * 6 + LEAVES * 12,
            Self::Log => (2 * LOG_SIDES + 6) * 6,
            Self::Stump => (STUMP_SIDES + 2 + FLARES * 2) * 6,
        }
    }
}

fn roll(seed: u32) -> f32 {
    (seed & 65535) as f32 / 65536.0
}

/// A log needs level forest floor under its whole length.
fn level_run(chunk: &GeneratedChunk, p: IVec3, angle: f32, half_cells: f32) -> bool {
    let (sin, cos) = angle.sin_cos();
    let steps = half_cells.ceil().max(1.0) as i32;
    for i in -steps..=steps {
        let t = i as f32 / steps as f32 * half_cells;
        let cell = p + IVec3::new((0.5 + cos * t).floor() as i32, 0, (0.5 + sin * t).floor() as i32);
        if !detritus::forest_floor(chunk.get_world(cell))
            || chunk.get_world(cell + IVec3::Y) != B::Air
        {
            return false;
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
pub(super) fn plan(
    chunk: &GeneratedChunk,
    out: &mut Vec<Detail>,
    p: IVec3,
    hash: u32,
    b: B,
    c: &Column,
    wet: f32,
    disturbance: f32,
    steps: f32,
) {
    if disturbance >= 0.4 || steps >= 0.5 {
        return;
    }
    let scale = chunk.voxel_meters;
    let centre = p.as_vec3() + Vec3::new(0.5, 1.0, 0.5);
    let conifer = c.needles > c.leaf_fall;
    let mut push = |form: Form, hash: u32, color: [f32; 3], pigment: f32, growth: f32, dry: f32| {
        out.push(Detail { p: centre, hash, kind: Kind::Understory(form), color, pigment, growth, dry });
    };

    let h = rehash(hash, 40_009);
    if c.wood_fall > 0.30
        && wet < 0.6
        && plant_anchor(p, scale, 7.0, 51_407)
        && roll(h) < 0.25 + 0.5 * c.wood_fall
    {
        let length = 1.6 + roll(h.rotate_left(9)) * 2.2;
        let angle = roll(h.rotate_left(16)) * TAU;
        if level_run(chunk, p, angle, length * 0.5 / scale) {
            let bark = if conifer { [0.30, 0.20, 0.14] } else { [0.34, 0.26, 0.18] };
            // Moss takes the upper side in damp and conifer woods.
            push(Form::Log, h, bark, 0.25 + 0.65 * wet.max(c.needles), length, 0.0);
        }
    }

    let h = rehash(hash, 40_013);
    if c.wood_fall > 0.22
        && c.root < 0.5
        && plant_anchor(p, scale, 11.0, 51_413)
        && roll(h) < 0.5
        && detritus::supported(chunk, p, 0.5, 0.5, 0.36 / scale)
    {
        let bark = if conifer { [0.28, 0.19, 0.13] } else { [0.32, 0.24, 0.17] };
        push(Form::Stump, h, bark, 0.2 + 0.6 * wet.max(c.needles), 0.8 + roll(h.rotate_left(9)) * 0.5, 0.0);
    }

    let h = rehash(hash, 40_037);
    // Young growth wants the half light of gaps and crown margins.
    let light = (c.edge * 0.9).max(c.shade * (1.0 - c.shade) * 3.2).min(1.0);
    if matches!(b, B::Grass | B::GroveMoss | B::Dirt)
        && c.root < 0.7
        && plant_anchor(p, scale, 2.3, 51_421)
        && roll(h) < light * (1.0 - disturbance) * (0.9 - 0.5 * c.needles)
    {
        let (color, height, shrub) = if c.rainforest > 0.4 {
            ([0.16, 0.36, 0.14], 0.7 + roll(h.rotate_left(9)) * 1.0, 0.0)
        } else if conifer {
            // Bilberry-like shrubs: low, twiggy, small leaved.
            ([0.20, 0.34, 0.16], 0.28 + roll(h.rotate_left(9)) * 0.30, 1.0)
        } else {
            ([0.30, 0.52, 0.16], 0.45 + roll(h.rotate_left(9)) * 1.0, 0.0)
        };
        push(Form::Sapling, h, color, 0.92 + 0.16 * c.local, height, shrub);
    }
}

pub(super) fn append(mesh: &mut ChunkMesh, d: &Detail, form: Form, scale: f32) {
    match form {
        Form::Sapling => sapling(mesh, d, scale),
        Form::Log => log(mesh, d, scale),
        Form::Stump => stump(mesh, d, scale),
    }
}

const WOOD: [f32; 4] = [0.91, 0.04, 5.0, 0.0];
const MOSS: [f32; 3] = [0.17, 0.27, 0.07];
const ENDGRAIN: [f32; 3] = [0.50, 0.38, 0.25];

fn tint(color: [f32; 3], gain: f32) -> [f32; 3] {
    color.map(|c| (c * gain).clamp(0.0, 1.0))
}

fn blend(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t.clamp(0.0, 1.0))
}

/// One flat quad facing `hint`. `points` are metres from the anchor.
fn quad(mesh: &mut ChunkMesh, d: &Detail, scale: f32, mut points: [Vec3; 4], hint: Vec3, colors: [[f32; 3]; 4], surface: [f32; 4], sway: bool) {
    let mut colors = colors;
    let mut normal = (points[1] - points[0]).cross(points[2] - points[0]);
    if normal.dot(hint) < 0.0 {
        points.swap(1, 3);
        colors.swap(1, 3);
        normal = -normal;
    }
    let normal = normal.try_normalize().unwrap_or(Vec3::Y);
    let index = mesh.vertices.len() as u32;
    for (point, color) in points.into_iter().zip(colors) {
        let mut surface = surface;
        if sway {
            surface[1] = point.y.max(0.0);
        }
        mesh.vertices.push(Vertex3 {
            pos: (d.p + point / scale).to_array(),
            color,
            normal: normal.to_array(),
            surface,
            ao_strength: 0.80 + (point.y / 0.5).clamp(0.0, 1.0) * 0.18,
        });
    }
    mesh.indices.extend([index, index + 1, index + 2, index, index + 2, index + 3]);
}

fn sapling(mesh: &mut ChunkMesh, d: &Detail, scale: f32) {
    let height = d.growth;
    let shrub = d.dry > 0.5;
    let leaf = [0.95, 0.0, TUFT_KIND, 0.0];
    let lean_angle = roll(d.hash.rotate_left(5)) * TAU;
    let lean = Vec3::new(lean_angle.cos(), 0.0, lean_angle.sin()) * (height * if shrub { 0.45 } else { 0.22 });
    let stem = |t: f32| lean * (t * t) + Vec3::Y * (height * t);
    let radius = 0.012 + 0.014 * height;
    let bark = [0.20, 0.15, 0.10];
    let top = stem(1.0);
    let corners = [Vec3::X, Vec3::Z, -Vec3::X, -Vec3::Z];
    for i in 0..4 {
        let (a, b) = (corners[i] * radius, corners[(i + 1) % 4] * radius);
        quad(mesh, d, scale, [a, b, top + b * 0.4, top + a * 0.4], a + b, [bark; 4], leaf, true);
    }
    let green = tint(d.color, d.pigment);
    for i in 0..LEAVES {
        let h = rehash(d.hash, 700 + i as u32);
        // Leaves start a third of the way up and crowd toward the tip.
        let t = if shrub { 0.15 } else { 0.32 } + (1.0 - if shrub { 0.15 } else { 0.32 }) * (i as f32 + 0.5) / LEAVES as f32;
        let from = stem(t);
        let angle = i as f32 * 2.399_963 + roll(d.hash) * TAU;
        let out = Vec3::new(angle.cos(), 0.0, angle.sin());
        let side = Vec3::Y.cross(out);
        let length = if shrub { 0.07 + 0.05 * roll(h) } else { (0.20 + 0.14 * roll(h)) * (0.80 + 0.50 * height) };
        let width = length * if shrub { 0.62 } else { 0.58 };
        // Held out level near the stem and drooping at the tip, as a spray.
        let rise = Vec3::Y * (length * (0.18 - 0.30 * roll(h.rotate_left(8))));
        let mid = from + out * (length * 0.55) + rise;
        let tip = from + out * length + rise - Vec3::Y * (length * 0.22);
        let shade = 0.82 + 0.30 * roll(h.rotate_left(16));
        let (dark, bright) = (tint(green, shade * 0.78), tint(green, shade * 1.12));
        let points = [from, mid + side * (width * 0.5), tip, mid - side * (width * 0.5)];
        let colors = [dark, bright, bright, bright];
        quad(mesh, d, scale, points, Vec3::Y, colors, leaf, true);
        // The underside: opaque, so it needs its own face.
        let n = mesh.vertices.len() as u32;
        mesh.indices.extend([n - 4, n - 2, n - 3, n - 4, n - 1, n - 2]);
    }
}

fn log(mesh: &mut ChunkMesh, d: &Detail, scale: f32) {
    let angle = roll(d.hash.rotate_left(16)) * TAU;
    let axis = Vec3::new(angle.cos(), 0.0, angle.sin());
    let side = axis.cross(Vec3::Y);
    let half = d.growth * 0.5;
    let radius = 0.10 + 0.09 * roll(d.hash.rotate_left(3));
    let bend = side * ((roll(d.hash.rotate_left(11)) - 0.5) * 0.10 * d.growth);
    // Sunk a little into the litter, thinner toward the crown end.
    let ring = |along: f32, r: f32, offset: Vec3| -> [Vec3; LOG_SIDES] {
        std::array::from_fn(|i| {
            let a = i as f32 / LOG_SIDES as f32 * TAU;
            axis * along + offset + Vec3::Y * (r * 0.80) + (side * a.cos() + Vec3::Y * a.sin()) * r
        })
    };
    let rings = [ring(-half, radius, Vec3::ZERO), ring(0.0, radius * 0.94, bend), ring(half, radius * 0.78, Vec3::ZERO)];
    let bark = tint(d.color, 0.92 + 0.16 * roll(d.hash.rotate_left(21)));
    for pair in rings.windows(2) {
        for i in 0..LOG_SIDES {
            let j = (i + 1) % LOG_SIDES;
            let a = (i as f32 + 0.5) / LOG_SIDES as f32 * TAU;
            let outward = side * a.cos() + Vec3::Y * a.sin();
            // Moss lies on the upper faces only.
            let color = blend(bark, MOSS, d.pigment * ((outward.y - 0.25) / 0.5).clamp(0.0, 1.0));
            quad(mesh, d, scale, [pair[0][i], pair[1][i], pair[1][j], pair[0][j]], outward, [color; 4], WOOD, false);
        }
    }
    for (end, hint) in [(&rings[0], -axis), (&rings[2], axis)] {
        for cap in [[0, 1, 2, 3], [0, 3, 4, 7], [4, 5, 6, 7]] {
            quad(mesh, d, scale, cap.map(|i| end[i]), hint, [ENDGRAIN; 4], WOOD, false);
        }
    }
}

fn stump(mesh: &mut ChunkMesh, d: &Detail, scale: f32) {
    let radius = 0.17 * d.growth;
    let height = 0.24 + 0.26 * roll(d.hash.rotate_left(13));
    let spoke = |i: usize| {
        let a = i as f32 / STUMP_SIDES as f32 * TAU + roll(d.hash) * TAU;
        Vec3::new(a.cos(), 0.0, a.sin())
    };
    let base: [Vec3; STUMP_SIDES] = std::array::from_fn(|i| spoke(i) * (radius * 1.12));
    // A snapped top: every corner breaks at its own height.
    let top: [Vec3; STUMP_SIDES] = std::array::from_fn(|i| {
        spoke(i) * (radius * 0.88) + Vec3::Y * (height * (0.72 + 0.50 * roll(rehash(d.hash, 300 + i as u32))))
    });
    let bark = tint(d.color, 1.0);
    for i in 0..STUMP_SIDES {
        let j = (i + 1) % STUMP_SIDES;
        let foot = blend(bark, MOSS, d.pigment * 0.7);
        quad(mesh, d, scale, [base[i], base[j], top[j], top[i]], spoke(i) + spoke(j), [foot, foot, bark, bark], WOOD, false);
    }
    let heart = blend(ENDGRAIN, MOSS, d.pigment * 0.45);
    quad(mesh, d, scale, [top[0], top[1], top[2], top[3]], Vec3::Y, [heart; 4], WOOD, false);
    quad(mesh, d, scale, [top[0], top[3], top[4], top[5]], Vec3::Y, [heart; 4], WOOD, false);
    // Root flares: low ridges running out from the foot into the ground.
    for k in 0..FLARES {
        let a = (k as f32 + roll(rehash(d.hash, 500 + k as u32)) * 0.6) / FLARES as f32 * TAU;
        let out = Vec3::new(a.cos(), 0.0, a.sin());
        let across = Vec3::Y.cross(out) * (radius * 0.42);
        let crest_in = out * (radius * 0.95) + Vec3::Y * (height * 0.55);
        let crest_out = out * (radius * (2.3 + roll(rehash(d.hash, 520 + k as u32)))) + Vec3::Y * 0.01;
        let color = blend(bark, MOSS, d.pigment * 0.5);
        quad(mesh, d, scale, [crest_in, crest_out, crest_out + across * 0.5 - Vec3::Y * 0.02, out * radius + across], across + Vec3::Y, [color; 4], WOOD, false);
        quad(mesh, d, scale, [crest_out, crest_in, out * radius - across, crest_out - across * 0.5 - Vec3::Y * 0.02], -across + Vec3::Y, [color; 4], WOOD, false);
    }
}
