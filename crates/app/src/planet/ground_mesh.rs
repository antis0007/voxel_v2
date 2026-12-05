//! Terrain mesh of a nearby foreign body, around the point under the eye.
//!
//! The patch is built in body axes around a snapped centre on a worker thread
//! and cached; the previous patch is drawn until its successor arrives. It
//! reaches past the body's horizon at every distance, so inside
//! `MESH_RANGE_SOI` sphere radii it is the whole visible body and the sky disc
//! is switched off (`planet::camera`). Vertices are eye-relative metres in the
//! eye's chart axes with `ao_strength = BODY_LANE + sun visibility`: the world
//! shader draws that lane without the home planet's projection or lighting.
use super::influence::{self, Frame};
use crate::mesh::{Vertex3, models::AUTHORED_SURFACE};
use engine_space::{BodyId, BodyKind};
use glam::{DVec3, IVec3};
use std::cell::RefCell;

/// The mesh starts to fade in this many sphere-of-influence radii from the body's centre.
pub const MESH_RANGE_SOI: f64 = 3.0;
/// Inside this many radii the mesh is opaque and the sky disc is hidden.
pub const MESH_FULL_SOI: f64 = 2.7;
/// `ao_strength` of a fully shadowed vertex. The shader's lane starts at 8 and
/// reads visibility from 10, so a value extrapolated at a triangle edge stays in the lane.
const BODY_LANE: f32 = 10.0;

const SEGMENTS: usize = 192;
const MAX_RINGS: usize = 128;
/// Rings a patch is given when the growth limit alone would ask for fewer: from orbit they go to the limb.
const FULL_RINGS: usize = 96;
/// Ring spacing under a walking eye, metres.
const NEAR_RING_M: f64 = 0.35;
/// Ring spacing under the eye as a share of its height above the ground.
const RING_PER_ALTITUDE: f64 = 0.02;
/// Past the evenly spaced rings under the eye, each ring is this much wider than the last.
const RING_GROWTH: f64 = 1.065;
/// Relief the reach allows for beyond the smooth horizon, metres.
const RELIEF_M: f64 = 120.0;
/// Altitude levels are this far apart; one cached patch serves a level.
const LEVEL: f64 = 1.25;
/// The sun moves this far, in radians, before shadows are rebaked.
const SUN_STEP: f64 = 0.004;
/// Pattern origin step, metres; a multiple of every texel size in `body_ground` (world_shader.wgsl).
const UV_CELL_M: f64 = 256.0;
/// Highland regolith and lava-plain basalt, sRGB.
const REGOLITH: [[f32; 3]; 2] = [[0.47, 0.47, 0.46], [0.40, 0.41, 0.43]];
const HELL_ROCK: [[f32; 3]; 2] = [[0.45, 0.32, 0.29], [0.33, 0.22, 0.22]];
/// Boulders are built while the innermost ring is at most this wide, metres.
const ROCK_FIRST_M: f64 = 1.5;
/// A boulder is drawn out to this distance plus `ROCK_RANGE_PER_M` for each metre of its size.
const ROCK_RANGE_M: f64 = 18.0;
const ROCK_RANGE_PER_M: f64 = 90.0;
/// Added to `surface.w` of boulder vertices; `body_ground` (world_shader.wgsl) reads it.
const ROCK_FLAG: f32 = 128.0;

/// Boulders around the patch centre, in body axes.
#[derive(Default)]
struct Rocks {
    /// Top of each boulder, where its sun visibility is taken, and its size.
    tops: Vec<(DVec3, f64)>,
    visibility: Vec<f32>,
    /// Boulder of each vertex.
    owner: Vec<u32>,
    points: Vec<DVec3>,
    normals: Vec<DVec3>,
    colors: Vec<[f32; 3]>,
    uv: Vec<[f32; 2]>,
}

const ICOSAHEDRON: [[usize; 3]; 20] = [
    [0, 11, 5], [0, 5, 1], [0, 1, 7], [0, 7, 10], [0, 10, 11], [1, 5, 9], [5, 11, 4], [11, 10, 2], [10, 7, 6], [7, 1, 8],
    [3, 9, 4], [3, 4, 2], [3, 2, 6], [3, 6, 8], [3, 8, 9], [4, 9, 5], [2, 4, 11], [6, 2, 10], [8, 6, 7], [9, 8, 1],
];
const OCTAHEDRON: [[usize; 3]; 8] = [[0, 2, 4], [2, 1, 4], [1, 3, 4], [3, 0, 4], [2, 0, 5], [1, 2, 5], [3, 1, 5], [0, 3, 5]];

fn rock_corners(large: bool) -> Vec<DVec3> {
    if large {
        let t = 1.618_034;
        [[-1.0, t, 0.0], [1.0, t, 0.0], [-1.0, -t, 0.0], [1.0, -t, 0.0], [0.0, -1.0, t], [0.0, 1.0, t], [0.0, -1.0, -t],
            [0.0, 1.0, -t], [t, 0.0, -1.0], [t, 0.0, 1.0], [-t, 0.0, -1.0], [-t, 0.0, 1.0]]
            .iter().map(|c| DVec3::from_array(*c).normalize()).collect()
    } else {
        vec![DVec3::X, DVec3::NEG_X, DVec3::Z, DVec3::NEG_Z, DVec3::Y, DVec3::NEG_Y]
    }
}

impl Rocks {
    /// A lumpy flat-faced boulder of half-width `size`, a third of it sunk into the ground at `foot`.
    fn push(&mut self, foot: DVec3, size: f64, shape: u32, palette: [f32; 3]) {
        use engine_core::hash::hash01;
        let roll = |salt: u32| f64::from(hash01(shape ^ salt.wrapping_mul(0x9e37_79b9)));
        let up = foot.normalize_or(DVec3::Y);
        let (sin, cos) = (roll(1) * std::f64::consts::TAU).sin_cos();
        let side = up.any_orthonormal_vector();
        let (e1, e2) = (side * cos + up.cross(side) * sin, up.cross(side) * cos - side * sin);
        let large = size > 0.2;
        let stretch = DVec3::new(0.8 + 0.5 * roll(2), 0.55 + 0.3 * roll(3), 0.8 + 0.5 * roll(4));
        let centre = foot + up * (size * stretch.y * 0.35);
        let corners: Vec<DVec3> = rock_corners(large).iter().enumerate()
            .map(|(i, c)| {
                let c = *c * stretch * (size * (0.7 + 0.45 * roll(10 + i as u32)));
                centre + e1 * c.x + up * c.y + e2 * c.z
            })
            .collect();
        let rock = self.tops.len() as u32;
        self.tops.push((centre + up * (size * stretch.y), size));
        let tone = (0.74 + 0.22 * roll(5)) as f32;
        let offset = DVec3::new(roll(6), roll(7), roll(8)) * 40.0;
        let faces: &[[usize; 3]] = if large { &ICOSAHEDRON } else { &OCTAHEDRON };
        for (f, face) in faces.iter().enumerate() {
            let [a, b, c] = face.map(|i| corners[i]);
            let n = (b - a).cross(c - a).normalize_or(up);
            let flipped = n.dot((a + b + c) / 3.0 - centre) < 0.0;
            let n = if flipped { -n } else { n };
            let (b, c) = if flipped { (c, b) } else { (b, c) };
            // Each face is its own flat sheet of pattern.
            let tx = n.any_orthonormal_vector();
            let ty = n.cross(tx);
            let shade = tone * (0.93 + 0.14 * roll(40 + f as u32) as f32);
            for p in [a, b, c] {
                let local = p - centre + offset;
                self.owner.push(rock);
                self.points.push(p);
                self.normals.push(n);
                self.colors.push(palette.map(|c| c * shade));
                self.uv.push([local.dot(tx) as f32, local.dot(ty) as f32]);
            }
        }
    }
}

/// Builds `shapes` boulders of both sizes and counts triangles whose winding faces inward or outward.
pub fn winding_report(shapes: u32) -> (u32, u32, u32) {
    let mut rocks = Rocks::default();
    for s in 0..shapes {
        let size = if s % 2 == 0 { 0.3 } else { 0.1 };
        rocks.push(DVec3::new(1000.0, 2000.0, -500.0 + f64::from(s)), size, s, [1.0; 3]);
    }
    let (mut inward, mut outward) = (0, 0);
    for (t, n) in rocks.points.chunks_exact(3).zip(rocks.normals.chunks_exact(3)) {
        if (t[1] - t[0]).cross(t[2] - t[0]).dot(n[0]) < 0.0 { inward += 1 } else { outward += 1 }
    }
    (inward + outward, inward, outward)
}

type Key = (u32, u16, IVec3, i32);

struct Patch {
    key: Key,
    centre: DVec3,
    t1: DVec3,
    t2: DVec3,
    radius: f64,
    /// Arc metres from the centre of each ring; `[0]` is the centre itself.
    radii: Vec<f64>,
    /// Body-axes points: the centre, then `SEGMENTS` per ring.
    points: Vec<DVec3>,
    normals: Vec<DVec3>,
    /// Vertex colour, sRGB.
    colors: Vec<[f32; 3]>,
    rocks: Rocks,
    /// Body-fixed pattern coordinates, metres.
    uv: Vec<[f32; 2]>,
    /// Origin of `uv` in `UV_CELL_M` cells on both axes, packed for `surface.w`.
    uv_origin: f32,
    /// Sun direction the visibility was baked for; zero before the first bake.
    sun: DVec3,
    visibility: Vec<f32>,
}

/// The drawn patch and the one being built to replace it.
struct Cache {
    patch: Option<Patch>,
    pending: Option<std::sync::mpsc::Receiver<Patch>>,
}

thread_local! {
    static CACHE: RefCell<Cache> = const { RefCell::new(Cache { patch: None, pending: None }) };
}

/// Ring arc radii from the centre out to `reach`: `gap` apart under the eye,
/// then geometric once that spacing is `RING_GROWTH - 1` of the distance.
fn ring_radii(gap: f64, reach: f64) -> Vec<f64> {
    let gap = gap.min(reach * 0.25).max(1e-3);
    let knee = (gap / (RING_GROWTH - 1.0)).min(reach);
    let mut radii = vec![0.0, gap];
    let mut r = gap;
    while r + gap < knee && radii.len() < MAX_RINGS / 2 {
        r += gap;
        radii.push(r);
    }
    let left = (MAX_RINGS + 1 - radii.len()) as f64;
    let spare = FULL_RINGS.saturating_sub(radii.len() - 1) as f64;
    let steps = ((reach / r).ln() / RING_GROWTH.ln()).ceil().max(spare).clamp(1.0, left);
    let growth = (reach / r).powf(1.0 / steps);
    radii.extend((1..=steps as i32).map(|k| r * growth.powi(k)));
    radii
}

fn index(ring: usize, j: usize) -> usize {
    if ring == 0 { 0 } else { 1 + (ring - 1) * SEGMENTS + j % SEGMENTS }
}

/// The two body axes that are not the dominant one of `centre`: a projection that stays put while the eye moves.
fn pattern_axes(centre: DVec3) -> (DVec3, DVec3) {
    let a = centre.abs();
    if a.x >= a.y && a.x >= a.z { (DVec3::Y, DVec3::Z) } else if a.y >= a.z { (DVec3::X, DVec3::Z) } else { (DVec3::X, DVec3::Y) }
}

fn build(seed: u32, body: BodyId, centre: DVec3, first: f64, reach: f64, key: Key, palette: [[f32; 3]; 2]) -> Patch {
    let radius = influence::body_radius(seed, body).max(1.0);
    let side = if centre.y.abs() < 0.9 { DVec3::Y } else { DVec3::X };
    let t1 = centre.cross(side).normalize();
    let t2 = centre.cross(t1);
    let radii = ring_radii(first, reach);
    let rings = radii.len() - 1;
    let mut points = Vec::with_capacity(1 + rings * SEGMENTS);
    // Each ring carries only the craters its own spacing resolves. A smaller
    // one would be a single vertex in a pit, drawn as a dash along the mesh
    // edges around it. Underfoot the spacing resolves all of them, so the
    // mesh there is the walked ground.
    let mut looks = Vec::with_capacity(1 + rings * SEGMENTS);
    let mut ground = |dir: DVec3, footprint: f64| {
        let (r, tone, maria) = influence::ground_sampled(seed, body, dir, footprint);
        looks.push((tone, maria));
        dir * r
    };
    points.push(ground(centre, 0.0));
    for (ring, &r) in radii.iter().enumerate().skip(1) {
        let (sin, cos) = (r / radius).min(std::f64::consts::PI).sin_cos();
        let footprint = (r - radii[ring - 1]).max(std::f64::consts::TAU * radius * sin / SEGMENTS as f64);
        for j in 0..SEGMENTS {
            let phi = j as f64 / SEGMENTS as f64 * std::f64::consts::TAU;
            points.push(ground(centre * cos + (t1 * phi.cos() + t2 * phi.sin()) * sin, footprint));
        }
    }
    let mut normals = vec![centre; points.len()];
    for ring in 1..=rings {
        for j in 0..SEGMENTS {
            let along = points[index(ring, j + 1)] - points[index(ring, j + SEGMENTS - 1)];
            let across = points[index((ring + 1).min(rings), j)] - points[index(ring - 1, j)];
            let n = across.cross(along).normalize_or(DVec3::ZERO);
            let outward = points[index(ring, j)].normalize();
            normals[index(ring, j)] = if n.dot(outward) < 0.0 { -n } else { n };
        }
    }
    // Rims and knolls are bright, floors and basins dark: height against the
    // neighbouring rings stands in for exposure age.
    let colors = (0..points.len())
        .map(|i| {
            let h = points[i].length();
            let (tone, maria) = looks[i];
            let broad = tone * (0.97 + ((h - radius) / 500.0) as f32).clamp(0.85, 1.08);
            let exposed = if i == 0 {
                0.0
            } else {
                let (ring, j) = (1 + (i - 1) / SEGMENTS, (i - 1) % SEGMENTS);
                let around = [index(ring - 1, j), index((ring + 1).min(rings), j), index(ring, j + 1), index(ring, j + SEGMENTS - 1)];
                let mean = around.iter().map(|&k| points[k].length()).sum::<f64>() / 4.0;
                let span = (radii[ring] - radii[ring - 1]).max(0.5);
                (((h - mean) / span) as f32 * 1.6).clamp(-0.08, 0.10)
            };
            let tone = (broad + exposed).clamp(0.45, 1.4);
            std::array::from_fn(|c| (palette[0][c] + (palette[1][c] - palette[0][c]) * maria) * tone)
        })
        .collect();
    let (u, v) = pattern_axes(centre);
    // Pattern metres are kept small: at body scale (thousands of metres) an
    // f32 holds half a millimetre, and the shader's per-pixel differences of
    // it near the eye broke into straight streaks. The whole cells go along
    // as two small integers in one float, 6 bits of fraction for the second.
    let cell = |axis: DVec3| ((centre.dot(axis) * radius / UV_CELL_M).round()).clamp(-31.0, 31.0);
    let (cell_u, cell_v) = (cell(u), cell(v));
    let uv = points.iter().map(|p| [(p.dot(u) - cell_u * UV_CELL_M) as f32, (p.dot(v) - cell_v * UV_CELL_M) as f32]).collect();
    let uv_origin = ((cell_u + 32.0) + (cell_v + 32.0) / 64.0) as f32;
    let visibility = vec![1.0; points.len()];
    let mut patch = Patch {
        key, centre, t1, t2, radius, radii, points, normals, colors, rocks: Rocks::default(), uv, uv_origin, sun: DVec3::ZERO, visibility,
    };
    if first <= ROCK_FIRST_M {
        let body_seed = seed ^ u32::from(body.0);
        let mut rocks = Rocks::default();
        for rock in engine_worldgen::moon::rocks_near(body_seed, radius, centre, ROCK_RANGE_M + ROCK_RANGE_PER_M * 1.7) {
            if rock.dir.distance(centre) * radius > ROCK_RANGE_M + ROCK_RANGE_PER_M * rock.size_m {
                continue;
            }
            // The boulder stands on the drawn mesh, which far from the eye is smoother than the walked ground.
            let Some(foot) = patch.ground_under(rock.dir) else { continue };
            let maria = engine_worldgen::moon::maria(body_seed, rock.dir) as f32;
            rocks.push(rock.dir * foot, rock.size_m, rock.shape, std::array::from_fn(|c| palette[0][c] + (palette[1][c] - palette[0][c]) * maria));
        }
        rocks.visibility = vec![1.0; rocks.tops.len()];
        patch.rocks = rocks;
    }
    patch
}

impl Patch {
    fn rings(&self) -> usize {
        self.radii.len() - 1
    }

    /// Ground radius under body point `q` read from the patch; `None` beyond its rim.
    fn ground_under(&self, q: DVec3) -> Option<f64> {
        let dir = q.normalize_or(self.centre);
        let arc = dir.dot(self.centre).clamp(-1.0, 1.0).acos() * self.radius;
        let rings = self.rings();
        if arc >= self.radii[rings] {
            return None;
        }
        let inner = (self.radii.partition_point(|&r| r <= arc) - 1).min(rings - 1);
        let ring = inner as f64 + (arc - self.radii[inner]) / (self.radii[inner + 1] - self.radii[inner]).max(1e-9);
        let turn = dir.dot(self.t2).atan2(dir.dot(self.t1)).rem_euclid(std::f64::consts::TAU) / std::f64::consts::TAU * SEGMENTS as f64;
        let (r0, j0) = ((ring.floor() as usize).min(rings - 1), turn.floor() as usize);
        let (fr, fj) = ((ring - r0 as f64).clamp(0.0, 1.0), turn - turn.floor());
        let at = |ring: usize, j: usize| self.points[index(ring, j)].length();
        let inner = at(r0, j0) + (at(r0, j0 + 1) - at(r0, j0)) * fj;
        let outer = at(r0 + 1, j0) + (at(r0 + 1, j0 + 1) - at(r0 + 1, j0)) * fj;
        Some(inner + (outer - inner) * fr)
    }

    /// Share of the sun seen from `p` past the patch's relief and the body's bulk; `spacing` is the mesh step there.
    fn sun_seen(&self, p: DVec3, spacing: f64, sun: DVec3) -> f32 {
        let start = p + p.normalize_or(self.centre) * (spacing * 0.02);
        let mut seen: f64 = 1.0;
        let mut t = spacing * 0.75;
        for _ in 0..150 {
            let q = start + sun * t;
            let Some(ground) = self.ground_under(q) else { break };
            // The sun's half-degree disc gives a penumbra that widens with distance.
            seen = seen.min(0.5 + (q.length() - ground) / (t * 0.03));
            if seen <= 0.0 {
                break;
            }
            // Near steps grow slowly enough that a crater rim cannot fall between
            // two samples; far ones only have hills and ranges to find.
            t *= if t < 40.0 { 1.07 } else { 1.12 };
        }
        // Past the rim only the body's own bulk can stand in the way.
        let along = p.dot(sun);
        if along < 0.0 && (p - sun * along).length() < self.radius - RELIEF_M {
            seen = 0.0;
        }
        seen.clamp(0.0, 1.0) as f32
    }

    /// Bakes the share of the sun each vertex and boulder sees.
    fn bake_sun(&mut self, sun: DVec3) {
        let rings = self.rings();
        let visibility = (0..self.points.len())
            .map(|i| {
                let ring = if i == 0 { 0 } else { 1 + (i - 1) / SEGMENTS };
                let spacing = (self.radii[(ring + 1).min(rings)] - self.radii[ring.saturating_sub(1)]).max(self.radii[1]) * 0.5;
                self.sun_seen(self.points[i], spacing, sun)
            })
            .collect();
        self.rocks.visibility = self.rocks.tops.iter().map(|&(top, size)| self.sun_seen(top, size, sun)).collect();
        // A shadow narrower than one segment lands on a single row of vertices
        // and would draw as a black line along that mesh edge; averaging with
        // the four neighbours turns it into the soft smear its width deserves.
        let raw: Vec<f32> = visibility;
        self.visibility = (0..raw.len())
            .map(|i| {
                if i == 0 {
                    return raw[0];
                }
                let (ring, j) = (1 + (i - 1) / SEGMENTS, (i - 1) % SEGMENTS);
                let around = raw[index(ring - 1, j)] + raw[index((ring + 1).min(rings), j)]
                    + raw[index(ring, j + 1)] + raw[index(ring, j + SEGMENTS - 1)];
                raw[i] * 0.5 + around * 0.125
            })
            .collect();
        self.sun = sun;
    }
}

/// `VOXEL_BODY_GROUND_DEBUG=1` prints the patch state once a second.
fn debug() -> bool {
    use std::sync::atomic::{AtomicU32, Ordering};
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static FRAME: AtomicU32 = AtomicU32::new(0);
    *ENABLED.get_or_init(|| std::env::var("VOXEL_BODY_GROUND_DEBUG").as_deref() == Ok("1"))
        && FRAME.fetch_add(1, Ordering::Relaxed) % 60 == 0
}

/// Body whose ground is drawn at the eye, with its opacity.
fn target(world: &crate::world::World, player: &crate::player::Player, eye_atlas: DVec3, tick: u64) -> Option<(BodyId, Frame, f32)> {
    if world.sample_config().is_hell() {
        let anchor = player.anchor?;
        return Some((anchor.body, Frame::for_world(world, anchor.body, tick)?, 1.0));
    }
    let system = influence::system()?;
    let home = system.id("home")?;
    (0..system.len() as u16)
        .map(BodyId)
        .filter(|&b| b != home && matches!(system.kind(b), BodyKind::Moon | BodyKind::Planet))
        .filter_map(|b| {
            let frame = Frame::for_world(world, b, tick)?;
            let radii = frame.to_body(eye_atlas).length() / system.soi(b)?;
            (radii < MESH_RANGE_SOI).then_some((b, frame, radii))
        })
        .min_by(|a, b| a.2.total_cmp(&b.2))
        .map(|(b, frame, radii)| (b, frame, ((MESH_RANGE_SOI - radii) / (MESH_RANGE_SOI - MESH_FULL_SOI)).clamp(0.0, 1.0) as f32))
}

/// Appends the nearby body's ground around the eye to the model scene.
pub fn draw(vertices: &mut Vec<Vertex3>, world: &crate::world::World, player: &crate::player::Player) {
    let tick = world.orbital.planet_tick;
    let scale = f64::from(world.voxel_scale.meters());
    let eye_atlas = player.precise_eye(world.voxel_scale) * scale;
    let Some((body, frame, coverage)) = target(world, player, eye_atlas, tick) else { return };
    let hell = world.sample_config().is_hell();
    // An anchored player's chart position was written from the frame of the
    // step that moved them; the day clock has advanced since, and the body
    // sweeps metres through the chart per tick. Reading the eye back through
    // this tick's frame put it under the ground or above it by that sweep.
    // The anchor is exact, and the chart axes it was posed with are recovered
    // from the upright frame the camera uses.
    let anchored = player.anchor.filter(|a| a.body == body).map(|a| {
        let axes = (player.gravity_frame.as_dquat() * a.upright.inverse()).normalize();
        (a.pos + axes.inverse() * (eye_atlas - player.precise_pos * scale), axes)
    });
    let (eye, axes) = anchored.unwrap_or_else(|| (frame.to_body(eye_atlas), frame.axes(eye_atlas)));
    let dir = eye.normalize_or(DVec3::Y);
    let radius = influence::body_radius(world.seed, body).max(1.0);
    let ground = influence::ground_radius(world.seed, body, dir);
    let altitude = (eye.length() - ground).max(0.0);
    // One patch per altitude level, sized for the top of the level.
    let level = (altitude.max(2.0).ln() / LEVEL.ln()).ceil() as i32;
    let top = LEVEL.powi(level);
    let first = (top * RING_PER_ALTITUDE).max(NEAR_RING_M);
    let horizon = ((radius - RELIEF_M).max(radius * 0.5) / (ground + top)).clamp(-1.0, 1.0).acos() + 0.03;
    let reach = radius * horizon.min(std::f64::consts::PI * 0.98);
    let snap = (first * 2.5).max(2.0);
    let snapped = (dir * ground / snap).round().as_ivec3();
    let key = (world.seed, body.0, snapped, level);
    let palette = if hell { HELL_ROCK } else { REGOLITH };
    let sun = (!hell).then(|| glam::Vec4::from_array(super::camera(eye_atlas, true, tick)[5]).truncate().as_dvec3())
        .filter(|sun| sun.length_squared() > 0.25)
        .map(|sun| axes.inverse() * sun.normalize());
    // Model range fade: a normal of length 2 - coverage dithers the mesh in.
    let fade = f64::from(2.0 - coverage);
    CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        if let Some(pending) = &cache.pending {
            match pending.try_recv() {
                Ok(patch) => {
                    cache.patch = Some(patch);
                    cache.pending = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => cache.pending = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        let stale = cache.patch.as_ref().is_none_or(|p| p.key != key || sun.is_some_and(|sun| p.sun.dot(sun) < SUN_STEP.cos()));
        if stale && cache.pending.is_none() {
            // Heights and the shadow march cost tens of milliseconds: off the frame.
            let (send, receive) = std::sync::mpsc::channel();
            let seed = world.seed;
            let centre = (snapped.as_dvec3() * snap).normalize_or(dir);
            let spawned = std::thread::Builder::new().name("body-ground".into()).spawn(move || {
                let mut patch = build(seed, body, centre, first, reach, key, palette);
                if let Some(sun) = sun {
                    patch.bake_sun(sun);
                }
                // The receiver is gone when the world closed first.
                let _ = send.send(patch);
            });
            if spawned.is_ok() {
                cache.pending = Some(receive);
            }
        }
        // A patch of another world or body is never a stand-in.
        let Some(patch) = cache.patch.as_ref().filter(|p| (p.key.0, p.key.1) == (key.0, key.1)) else { return };
        // Each point is posed once; triangles then copy it.
        let posed: Vec<Vertex3> = (0..patch.points.len())
            .map(|i| Vertex3 {
                pos: (axes * (patch.points[i] - eye)).as_vec3().to_array(),
                color: patch.colors[i],
                normal: (axes * patch.normals[i] * fade).as_vec3().to_array(),
                surface: [patch.uv[i][0], patch.uv[i][1], AUTHORED_SURFACE, patch.uv_origin],
                ao_strength: BODY_LANE + patch.visibility[i],
            })
            .collect();
        if debug() {
            let under = influence::ground_radius(world.seed, body, dir);
            eprintln!(
                "[body-ground] anchored={} eye_r={:.2} ground_r={:.2} height={:.2} level={level} first={first:.2} reach={reach:.0} rings={} centre_off={:.2} up_y={:.4} nearest={:.2} pitch={:.2} spring={:.2} eye_up={:.2}",
                player.anchor.is_some_and(|a| a.body == body), eye.length(), under, eye.length() - under, patch.rings(),
                (patch.centre * under).distance(dir * under), (axes * dir).y,
                posed.iter().map(|v| glam::Vec3::from_array(v.pos).length()).fold(f32::MAX, f32::min), player.pitch,
                player.step_camera_offset, (eye_atlas - player.precise_pos * scale).length());
            if let Some(a) = player.anchor.filter(|a| a.body == body) {
                let up = a.pos.normalize_or(DVec3::Y);
                eprintln!("[body-ground]   anchor_r={:.2} anchor_ground={:.2} upright_up={:.3} eye_off_up={:.2} on_ground={} tick={}",
                    a.pos.length(), influence::ground_radius(world.seed, body, up), (a.upright * DVec3::Y).dot(up),
                    (eye - a.pos).dot(up), player.on_ground, tick);
            }
        }
        let mut triangle = |a: usize, b: usize, c: usize| {
            let (pa, pb, pc) = (patch.points[a], patch.points[b], patch.points[c]);
            let (b, c) = if (pb - pa).cross(pc - pa).dot(pa) < 0.0 { (c, b) } else { (b, c) };
            vertices.extend([posed[a], posed[b], posed[c]]);
        };
        for ring in 1..=patch.rings() {
            for j in 0..SEGMENTS {
                if ring == 1 {
                    triangle(0, index(1, j), index(1, j + 1));
                    continue;
                }
                let (a, b, c, d) = (index(ring - 1, j), index(ring - 1, j + 1), index(ring, j), index(ring, j + 1));
                triangle(a, c, d);
                triangle(a, d, b);
            }
        }
        let rocks = &patch.rocks;
        vertices.extend((0..rocks.points.len()).map(|i| Vertex3 {
            pos: (axes * (rocks.points[i] - eye)).as_vec3().to_array(),
            color: rocks.colors[i],
            normal: (axes * rocks.normals[i] * fade).as_vec3().to_array(),
            surface: [rocks.uv[i][0], rocks.uv[i][1], AUTHORED_SURFACE, patch.uv_origin + ROCK_FLAG],
            ao_strength: BODY_LANE + rocks.visibility[rocks.owner[i] as usize],
        }));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moon_patch(first: f64, reach: f64) -> Patch {
        let moon = influence::system().unwrap().id("moon").unwrap();
        let centre = DVec3::new(0.3, 0.9, 0.2).normalize();
        build(5, moon, centre, first, reach, (5, moon.0, IVec3::ZERO, 0), REGOLITH)
    }

    #[test]
    fn rings_grow_to_the_reach() {
        for (first, reach) in [(0.35, 1_000.0), (300.0, 6_000.0), (900.0, 1_000.0)] {
            let radii = ring_radii(first, reach);
            assert_eq!(radii[0], 0.0);
            assert!((radii.last().unwrap() - reach).abs() < 1e-6 * reach);
            assert!(radii.len() <= MAX_RINGS + 1);
            assert!(radii.windows(2).all(|w| w[1] > w[0]));
        }
    }

    #[test]
    fn patch_normals_face_outward_and_points_sit_on_the_ground() {
        let patch = moon_patch(0.35, 600.0);
        let moon = BodyId(patch.key.1);
        for (i, (p, n)) in patch.points.iter().zip(&patch.normals).enumerate() {
            assert!(n.dot(p.normalize()) > 0.2, "normal {n} at {p}");
            let ground = influence::ground_radius(5, moon, p.normalize());
            // The first rings resolve all but centimetres of relief; farther out small craters are dropped.
            let near = i <= 3 * SEGMENTS;
            assert!((p.length() - ground).abs() < if near { 0.05 } else { 4.0 }, "vertex {i}");
        }
    }

    #[test]
    fn patch_lookup_returns_its_own_vertices() {
        let patch = moon_patch(40.0, 3_000.0);
        for i in (0..patch.points.len()).step_by(37) {
            let p = patch.points[i];
            let Some(ground) = patch.ground_under(p) else { continue };
            assert!((ground - p.length()).abs() < 0.5, "vertex {i}: {ground} vs {}", p.length());
        }
        assert!(patch.ground_under(-patch.centre * patch.radius).is_none());
    }

    #[test]
    fn noon_is_lit_and_the_far_side_is_dark() {
        let mut patch = moon_patch(300.0, 6_000.0);
        patch.bake_sun(patch.centre);
        assert!(patch.visibility[0] > 0.99);
        let lit = patch.visibility.iter().filter(|v| **v > 0.5).count();
        assert!(lit * 2 > patch.visibility.len(), "{lit} of {} lit at noon", patch.visibility.len());
        patch.bake_sun(-patch.centre);
        assert_eq!(patch.visibility[0], 0.0);
    }
}
