//! Lit, metre-scaled entity geometry, streamed separately from immutable terrain.

//! Moving parts advance from simulation state, never wall-clock render time.

use super::Vertex3;

use crate::world::{
    World,
    factory::{self, Kind},
    inventory::ItemStack,
};

use glam::{IVec3, Quat, Vec3};

mod conduit;
pub(crate) mod chest;
mod freight;
mod particle;
mod spell_fx;
mod precipitation;
mod realm_air;
mod highfold_sea;
mod aquatic;
pub(crate) use aquatic::export_art as export_aquatic_art;
pub(crate) mod voxel_asset;
mod machine_casing;
pub(crate) mod transmission;
pub(crate) mod bin;
mod wand;
pub(crate) mod held_item;
pub(crate) mod wand_kit;
pub(crate) mod reference_sprites;
pub(crate) mod sword_art;
pub(crate) mod wand_sprite;
mod network_player;
mod traversal;
mod wayfarer;
mod melee_arm;
mod wand_asset;
pub(crate) mod wand_pose;
pub(crate) mod fingers;
#[cfg(test)]
mod wand_checks;
#[cfg(test)]
mod cuboid_tests;
mod hart;
mod orbital;
pub(crate) use orbital::{megastructure_vertex_counts,megastructure_lod_tier_vertex_counts};
pub mod posed;
pub use hart::HartPose;

/// Vertex-coloured moving geometry, never a terrain/biome material (family 0).
pub const AUTHORED_SURFACE: f32 = 39.0;

/// Metre-sized remote player geometry; all positions remain in block coordinates.
#[cfg(feature = "multiplayer")]
pub fn append_network_player(vertices: &mut Vec<Vertex3>, scale: f32, position: Vec3, yaw: f32,
    pitch: f32, phase: f32, stride: f32, flying: bool, attack: f32, id: u32, frame: Quat) {
    let mut mesh=Model::with_vertices(scale,std::mem::take(vertices));
    mesh.set_surface_kind(AUTHORED_SURFACE);
    let begin = mesh.vertices.len();
    network_player::draw(&mut mesh,position*scale,yaw,pitch,phase,stride,flying,attack,id);
    let origin = position * scale;
    for vertex in &mut mesh.vertices[begin..] {
        vertex.pos = (origin + frame * (Vec3::from_array(vertex.pos) - origin)).to_array();
        vertex.normal = (frame * Vec3::from_array(vertex.normal)).to_array();
    }
    *vertices=mesh.vertices;
}

pub struct Model {
    pub vertices: Vec<Vertex3>,

    scale: f32,

    surface_kind: f32,

    /// Per-part PBR roughness & metallic used when `surface_kind == VEHICLE_PBR_SURFACE` (75.0).
    pbr_roughness: f32,
    pbr_metallic: f32,

    alpha: f32,

    /// Transient erosion-front marker in the unused glow specular channel.
    /// Ordinary glow keeps 0.42; negative values drive the shader's rim light.
    dissolve: f32,
}

/// Dedicated PBR vehicle/Spartan material kind (world_shader.wgsl::kind == 75):
/// local-space clean albedo (no swimming world iron grain), true metallic & roughness, F0 = 0.04.
const VEHICLE_PBR_SURFACE: f32 = 75.0;

impl Model {
    /// Author texels before the part rotates, so armour grain follows its joints.
    pub fn material_box(&mut self, c: Vec3, size: Vec3, rotation: Quat,
        color: [f32;3], kind: f32, energy: f32) {
        let mark = self.mark();
        let previous = self.surface_kind;
        // Creature finishes extend the model palette without aliasing packed
        // voxel keys. Neutral family 39 carries the creature finish in w.
        let creature=(69.0..=72.0).contains(&kind);
        self.surface_kind = if creature { AUTHORED_SURFACE } else { kind };
        self.cuboid(c, size, Quat::IDENTITY, color, 0.0);
        self.bake_model_uv_since(mark, c, self.surface_kind);
        for vertex in &mut self.vertices[mark..] { vertex.surface[3] = if creature {kind} else {energy.clamp(0.0,1.0)}; }
        self.rotate_since(mark, c, rotation);
        self.surface_kind = previous;
    }
    pub fn scale_meters(&self) -> f32 { self.scale }

    /// Dithered distance fade for everything drawn since `mark`, using the
    /// chunk-arrival screen dither: coverage 1 draws whole, lower drops an
    /// ordered share of pixels. Carried as the normal's length (2 - coverage);
    /// the vertex shader decodes it per vertex and re-normalises. Call last:
    /// `scale_since` re-normalises normals and would erase it.
    pub fn fade_since(&mut self, mark: usize, coverage: f32) {
        if coverage >= 0.999 { return; }
        let length = 2.0 - coverage.clamp(0.0, 1.0);
        for vertex in &mut self.vertices[mark..] {
            vertex.normal = (Vec3::from_array(vertex.normal).normalize_or(Vec3::Y) * length).to_array();
        }
    }

    /// Closed rectangular limb, with material coordinates aligned to the bone.
    pub fn material_beam(&mut self, a: Vec3, b: Vec3, radius: f32, color: [f32;3], kind: f32) {
        let delta=b-a;
        if delta.length_squared()<1e-8 { return; }
        self.material_box((a+b)*0.5,Vec3::new(radius*2.0,delta.length(),radius*2.0),
            Quat::from_rotation_arc(Vec3::Y,delta.normalize()),color,kind,0.0);
    }

    pub fn mark(&self) -> usize {
        self.vertices.len()
    }

    pub fn rotate_since(&mut self, mark: usize, pivot: Vec3, rotation: Quat) {
        for vertex in &mut self.vertices[mark..] {
            vertex.pos = ((pivot + rotation * (Vec3::from_array(vertex.pos) * self.scale - pivot))
                / self.scale)
                .to_array();

            vertex.normal = (rotation * Vec3::from_array(vertex.normal)).to_array();
        }
    }

    pub fn scale_since(&mut self, mark: usize, pivot: Vec3, stretch: Vec3) {
        for v in &mut self.vertices[mark..] {
            v.pos = ((pivot + (Vec3::from_array(v.pos) * self.scale - pivot) * stretch)
                / self.scale)
                .to_array();

            v.normal = (Vec3::from_array(v.normal) / stretch)
                .normalize_or_zero()
                .to_array();
        }
    }

    fn new(scale: f32) -> Self {
        Self::with_vertices(scale, Vec::with_capacity(65536))
    }

    pub(crate) fn with_vertices(scale: f32, vertices: Vec<Vertex3>) -> Self {
        Self {
            vertices,

            scale,

            surface_kind: 41.0,
            pbr_roughness: 0.44,
            pbr_metallic: 0.35,

            alpha: 1.0,

            dissolve: 0.0,
        }
    }

    /// Select the shader material for non-glow model pieces. The wand hand uses
    /// the dedicated skin/leather branch instead of inheriting brushed machinery.
    pub fn set_surface_kind(&mut self, kind: f32) -> f32 {
        std::mem::replace(&mut self.surface_kind, kind)
    }

    /// A model's material changes must not recolour the next entity or tool.
    pub fn with_surface_kind(&mut self, kind: f32, draw: impl FnOnce(&mut Self)) {
        let previous = self.set_surface_kind(kind);
        draw(self);
        self.set_surface_kind(previous);
    }

    /// Scoped PBR roughness & metallic override for vehicle/character sub-parts.
    pub fn with_pbr(&mut self, roughness: f32, metallic: f32, draw: impl FnOnce(&mut Self)) {
        let prev_k = self.surface_kind;
        let prev_r = self.pbr_roughness;
        let prev_m = self.pbr_metallic;
        self.surface_kind = VEHICLE_PBR_SURFACE;
        self.pbr_roughness = roughness.clamp(0.06, 1.0);
        self.pbr_metallic = metallic.clamp(0.0, 1.0);
        draw(self);
        self.surface_kind = prev_k;
        self.pbr_roughness = prev_r;
        self.pbr_metallic = prev_m;
    }

    /// Bake planar UVs before rigid animation; authored body pixels travel with it.
    pub fn bake_model_uv_since(&mut self, start: usize, origin: Vec3, kind: f32) {
        for v in &mut self.vertices[start..] {
            if v.surface[2] != kind { continue; }
            let p=Vec3::from_array(v.pos)*self.scale-origin;
            let n=Vec3::from_array(v.normal).abs();
            let uv=if n.y>=n.x && n.y>=n.z {[p.x,p.z]}
                else if n.x>=n.z {[p.z,p.y]} else {[p.x,p.y]};
            v.surface[0]=uv[0];v.surface[1]=uv[1];
        }
    }

    fn triangle_surface(&self, glow: f32) -> [f32; 4] {
        if glow <= 0.0 && self.surface_kind == VEHICLE_PBR_SURFACE {
            return [
                self.pbr_roughness,
                0.04, // maps to physical dielectric reflectance 0.5 (F0 = 0.04)
                VEHICLE_PBR_SURFACE,
                self.pbr_metallic,
            ];
        }
        let roughness_or_alpha = if glow > 0.0 && self.alpha < 0.995 {
            -self.alpha.clamp(0.06, 0.98)
        } else {
            0.48
        };
        [
            roughness_or_alpha,
            // Negative is the dissolve tag. Normal glow meshes keep the
            // old 0.42 specular value, so they are never mistaken for a
            // particle half-way through its erosion.
            if self.dissolve > 0.0 {
                -self.dissolve.clamp(0.0, 1.0)
            } else {
                0.42
            },
            if glow > 0.0 { 40.0 } else { self.surface_kind },
            glow,
        ]
    }

    fn triangle_smooth(&mut self, mut p: [Vec3; 3], mut n: [Vec3; 3], color: [f32; 3], glow: f32) {
        let avg_n = (n[0] + n[1] + n[2]).normalize_or(Vec3::Y);
        if (p[1] - p[0]).cross(p[2] - p[0]).dot(avg_n) < 0.0 {
            p.swap(1, 2);
            n.swap(1, 2);
        }
        let surface = self.triangle_surface(glow);
        for i in 0..3 {
            self.vertices.push(Vertex3 {
                pos: (p[i] / self.scale).to_array(),
                normal: n[i].normalize_or(avg_n).to_array(),
                color,
                surface,
                ao_strength: 1.0,
            });
        }
    }

    fn triangle(&mut self, mut p: [Vec3; 3], normal: Vec3, color: [f32; 3], glow: f32) {
        if (p[1] - p[0]).cross(p[2] - p[0]).dot(normal) < 0.0 {
            p.swap(1, 2);
        }
        let surface = self.triangle_surface(glow);

        for p in p {
            self.vertices.push(Vertex3 {
                pos: (p / self.scale).to_array(),

                normal: normal.to_array(),

                color,

                surface,

                ao_strength: 1.0,
            });
        }
    }

    pub fn cuboid(&mut self, c: Vec3, size: Vec3, rot: Quat, color: [f32; 3], glow: f32) {
        self.cuboid_faces(c, size, rot, color, glow, 0b11_1111);
    }

    #[inline]
    fn cuboid_faces(&mut self, c: Vec3, size: Vec3, rot: Quat, color: [f32; 3], glow: f32, faces: u8) {
        // Adjacent faces share corners, including rotation, translation and scale.
        let half = size * 0.5;
        let corners = [
            Vec3::new(-half.x, -half.y, -half.z),
            Vec3::new(half.x, -half.y, -half.z),
            Vec3::new(-half.x, half.y, -half.z),
            Vec3::new(half.x, half.y, -half.z),
            Vec3::new(-half.x, -half.y, half.z),
            Vec3::new(half.x, -half.y, half.z),
            Vec3::new(-half.x, half.y, half.z),
            Vec3::new(half.x, half.y, half.z),
        ].map(|p| c + rot * p);
        let positions = corners.map(|p| (p / self.scale).to_array());
        let surface = self.triangle_surface(glow);
        for (face, (normal, [a, b, c, d])) in [
            (Vec3::X, [1, 3, 7, 5]),
            (-Vec3::X, [0, 4, 6, 2]),
            (Vec3::Y, [2, 6, 7, 3]),
            (-Vec3::Y, [0, 1, 5, 4]),
            (Vec3::Z, [4, 5, 7, 6]),
            (-Vec3::Z, [0, 2, 3, 1]),
        ].into_iter().enumerate() {
            if faces & (1 << face) == 0 {
                continue;
            }
            let normal = rot * normal;
            // Test both triangles in world space, as triangle() does. Negative
            // or collapsed dimensions still preserve the original winding.
            let vertex = |index: usize| Vertex3 {
                pos: positions[index], normal: normal.to_array(), color,
                surface, ao_strength: 1.0,
            };
            let vertices = [vertex(a), vertex(b), vertex(c), vertex(d)];
            let first = if (corners[b] - corners[a]).cross(corners[c] - corners[a]).dot(normal) < 0.0 {
                [vertices[0], vertices[2], vertices[1]]
            } else {
                [vertices[0], vertices[1], vertices[2]]
            };
            let second = if (corners[c] - corners[a]).cross(corners[d] - corners[a]).dot(normal) < 0.0 {
                [vertices[0], vertices[3], vertices[2]]
            } else {
                [vertices[0], vertices[2], vertices[3]]
            };
            self.vertices.extend_from_slice(&[
                first[0], first[1], first[2], second[0], second[1], second[2],
            ]);
        }
    }

    pub fn beam(&mut self, a: Vec3, b: Vec3, radius: f32, color: [f32; 3], glow: f32) {
        let axis = (b - a).normalize_or_zero();

        if axis.length_squared() < 0.5 {
            return;
        }

        let u = axis
            .cross(if axis.y.abs() < 0.9 { Vec3::Y } else { Vec3::X })
            .normalize();

        let v = axis.cross(u);

        for i in 0..8 {
            let t = i as f32 * std::f32::consts::TAU / 8.0;

            let t2 = (i + 1) as f32 * std::f32::consts::TAU / 8.0;

            let r = (u * t.cos() + v * t.sin()) * radius;

            let r2 = (u * t2.cos() + v * t2.sin()) * radius;

            let n = (r + r2).normalize();

            self.triangle([a + r, b + r, b + r2], n, color, glow);

            self.triangle([a + r, b + r2, a + r2], n, color, glow);

            self.triangle([a, a + r2, a + r], -axis, color, glow);

            self.triangle([b, b + r, b + r2], axis, color, glow);
        }
    }

    pub fn orb(&mut self, c: Vec3, r: f32, color: [f32; 3], glow: f32) {
        for y in [-1.0, 1.0] {
            for x in [-1.0, 1.0] {
                for z in [-1.0, 1.0] {
                    let p = [
                        c + Vec3::Y * r * y,
                        c + Vec3::X * r * x,
                        c + Vec3::Z * r * z,
                    ];

                    self.triangle(p, Vec3::new(x, y, z).normalize(), color, glow);
                }
            }
        }
    }

    /// Tapered / sloped trapezoidal armor box oriented by `rot`.
    /// `bottom_size` applies at `-size.y/2` and `top_size` at `+size.y/2`, with `top_shift` offsetting the top face.
    #[allow(clippy::too_many_arguments)]
    pub fn tapered_box(
        &mut self,
        c: Vec3,
        bottom_size: Vec3,
        top_size: Vec3,
        height: f32,
        top_shift: Vec3,
        rot: Quat,
        color: [f32; 3],
        glow: f32,
    ) {
        let hb = bottom_size * 0.5;
        let ht = top_size * 0.5;
        let hy = height * 0.5;
        let corners = [
            Vec3::new(-hb.x, -hy, -hb.z),
            Vec3::new(hb.x, -hy, -hb.z),
            Vec3::new(-ht.x, hy, -ht.z) + top_shift,
            Vec3::new(ht.x, hy, -ht.z) + top_shift,
            Vec3::new(-hb.x, -hy, hb.z),
            Vec3::new(hb.x, -hy, hb.z),
            Vec3::new(-ht.x, hy, hb.z) + top_shift,
            Vec3::new(ht.x, hy, hb.z) + top_shift,
        ]
        .map(|p| c + rot * p);
        for quad in [
            [1usize, 3, 7, 5],
            [0, 4, 6, 2],
            [2, 6, 7, 3],
            [0, 1, 5, 4],
            [4, 5, 7, 6],
            [0, 2, 3, 1],
        ] {
            let [a, b, ci, d] = quad;
            let face_center = (corners[a] + corners[b] + corners[ci] + corners[d]) * 0.25;
            let mut n = (corners[b] - corners[a]).cross(corners[ci] - corners[a]);
            if n.length_squared() < 1e-8 {
                n = (corners[ci] - corners[a]).cross(corners[d] - corners[a]);
            }
            if n.length_squared() < 1e-8 {
                continue;
            }
            n = n.normalize();
            if n.dot(face_center - c) < 0.0 {
                n = -n;
                self.triangle([corners[a], corners[ci], corners[b]], n, color, glow);
                self.triangle([corners[a], corners[d], corners[ci]], n, color, glow);
            } else {
                self.triangle([corners[a], corners[b], corners[ci]], n, color, glow);
                self.triangle([corners[a], corners[ci], corners[d]], n, color, glow);
            }
        }
    }

    /// N-sided tapered cylinder or cone from `a` (radius `r_a`) to `b` (radius `r_b`).
    #[allow(clippy::too_many_arguments)]
    pub fn cylinder_tapered(
        &mut self,
        a: Vec3,
        b: Vec3,
        r_a: f32,
        r_b: f32,
        segs: usize,
        color: [f32; 3],
        glow: f32,
    ) {
        let axis_vec = b - a;
        let len = axis_vec.length();
        if len < 1e-5 || segs < 3 {
            return;
        }
        let axis = axis_vec / len;
        let u = axis.cross(if axis.y.abs() < 0.9 { Vec3::Y } else { Vec3::X }).normalize();
        let v = axis.cross(u);
        let slope_bias = (r_a - r_b) / len;
        let step = std::f32::consts::TAU / segs as f32;
        for i in 0..segs {
            let t1 = i as f32 * step;
            let t2 = (i + 1) as f32 * step;
            let d1 = u * t1.cos() + v * t1.sin();
            let d2 = u * t2.cos() + v * t2.sin();
            let n1 = (d1 + axis * slope_bias).normalize_or(d1);
            let n2 = (d2 + axis * slope_bias).normalize_or(d2);
            let pa1 = a + d1 * r_a;
            let pa2 = a + d2 * r_a;
            let pb1 = b + d1 * r_b;
            let pb2 = b + d2 * r_b;
            // Smooth radial normals along cylinder/cone side walls (no harsh low-poly faceting!)
            self.triangle_smooth([pa1, pb1, pb2], [n1, n1, n2], color, glow);
            self.triangle_smooth([pa1, pb2, pa2], [n1, n2, n2], color, glow);
            if r_a > 1e-4 {
                let mut cap_n = (pa2 - a).cross(pa1 - a).normalize_or_zero();
                if cap_n.dot(-axis) < 0.0 {
                    cap_n = -cap_n;
                    self.triangle([a, pa1, pa2], cap_n, color, glow);
                } else {
                    self.triangle([a, pa2, pa1], cap_n, color, glow);
                }
            }
            if r_b > 1e-4 {
                let mut cap_n = (pb1 - b).cross(pb2 - b).normalize_or_zero();
                if cap_n.dot(axis) < 0.0 {
                    cap_n = -cap_n;
                    self.triangle([b, pb2, pb1], cap_n, color, glow);
                } else {
                    self.triangle([b, pb1, pb2], cap_n, color, glow);
                }
            }
        }
    }

    /// True 16-segment cylindrical off-road wheel with dish rim, lug hub & tread lugs.
    #[allow(clippy::too_many_arguments)]
    pub fn detailed_wheel(
        &mut self,
        hub: Vec3,
        rot: Quat,
        radius: f32,
        width: f32,
        tire: [f32; 3],
        sidewall: [f32; 3],
        rim: [f32; 3],
        hub_col: [f32; 3],
    ) {
        let w_half = Vec3::X * (width * 0.5);
        // Matte vulcanized rubber tire carcass & chamfered sidewall
        self.with_pbr(0.88, 0.0, |m| {
            m.cylinder_tapered(
                hub - w_half * 0.78,
                hub + w_half * 0.78,
                radius * 0.96,
                radius * 0.96,
                16,
                tire,
                0.0,
            );
            m.cylinder_tapered(hub - w_half, hub - w_half * 0.78, radius * 0.80, radius * 0.96, 16, sidewall, 0.0);
            m.cylinder_tapered(hub + w_half * 0.78, hub + w_half, radius * 0.96, radius * 0.80, 16, sidewall, 0.0);
            for lug in 0..12 {
                let a = lug as f32 * (std::f32::consts::TAU / 12.0);
                let offset = Vec3::new(0.0, a.cos(), a.sin()) * (radius * 0.96);
                let odd_shift = if lug % 2 == 0 { width * 0.14 } else { -width * 0.14 };
                m.cuboid(
                    hub + offset + Vec3::new(odd_shift, 0.0, 0.0),
                    Vec3::new(width * 0.34, 0.045, 0.09),
                    Quat::from_rotation_x(a),
                    tire.map(|c| c * 0.78),
                    0.0,
                );
            }
        });
        // Brushed metallic alloy dish rim, spokes & locking hub
        self.with_pbr(0.30, 0.85, |m| {
            m.cylinder_tapered(
                hub - w_half * 0.86,
                hub + w_half * 0.86,
                radius * 0.56,
                radius * 0.56,
                12,
                rim,
                0.0,
            );
            m.cylinder_tapered(
                hub - w_half * 0.94,
                hub + w_half * 0.94,
                radius * 0.24,
                radius * 0.24,
                8,
                hub_col,
                0.0,
            );
            for sp in 0..5 {
                let a = sp as f32 * (std::f32::consts::TAU / 5.0);
                let dir = Vec3::new(0.0, a.cos(), a.sin());
                m.cuboid(
                    hub + dir * (radius * 0.38),
                    Vec3::new(width * 0.92, radius * 0.24, 0.045),
                    Quat::from_rotation_x(a),
                    hub_col,
                    0.0,
                );
            }
        });
        let _ = rot;
    }

    /// Renders a glowing translucent 3D voxel cuboid (used for Noita-style 3D micro-voxel particles,
    /// crystalline shards, and floating temple pixel-glyphs).
    pub fn glow_voxel(
        &mut self,
        c: Vec3,
        size: Vec3,
        rot: Quat,
        color: [f32; 3],
        glow: f32,
        alpha: f32,
    ) {
        self.glow_voxel_with_dissolve(c, size, rot, color, glow, alpha, 0.0);
    }

    /// Legacy shrinking glow voxel with an erosion-front marker. Volumetric
    /// particle erosion uses `eroding_particle`, including actual cut faces.
    pub fn glow_voxel_with_dissolve(
        &mut self,
        c: Vec3,
        size: Vec3,
        rot: Quat,
        color: [f32; 3],
        glow: f32,
        alpha: f32,
        dissolve: f32,
    ) {
        let prev_alpha = self.alpha;
        let prev_dissolve = self.dissolve;
        self.alpha = alpha;
        self.dissolve = dissolve.clamp(0.0, 1.0);
        // The shader no longer erodes the face, so a dying piece shrinks here.
        // Shrinking the geometry is anchored to the piece's own centre, which a
        // world-grid discard could not be.
        let remaining = 1.0 - 0.8 * self.dissolve;
        self.cuboid(c, size * remaining, rot, color, glow.max(0.1));
        self.alpha = prev_alpha;
        self.dissolve = prev_dissolve;
    }

    /// Renders a glowing translucent 3D octahedron orb with Fresnel rim boost.
    pub fn glow_orb(&mut self, c: Vec3, r: f32, color: [f32; 3], glow: f32, alpha: f32) {
        let prev = self.alpha;
        self.alpha = alpha;
        self.orb(c, r, color, glow.max(0.1));
        self.alpha = prev;
    }

    /// Renders a glowing translucent 3D energy beam.
    pub fn glow_beam(
        &mut self,
        a: Vec3,
        b: Vec3,
        radius: f32,
        color: [f32; 3],
        glow: f32,
        alpha: f32,
    ) {
        let prev = self.alpha;
        self.alpha = alpha;
        self.beam(a, b, radius, color, glow.max(0.1));
        self.alpha = prev;
    }

    /// Opt-in spell current, measured along the beam in metres. Values below
    /// -2 in the unused glow specular channel distinguish it from particles'
    /// [-1, 0] dissolve tag and orbital mesh tags. The coordinate continues
    /// across segments, so a moving pulse follows bends without restarting.
    pub fn spell_current(
        &mut self, a: Vec3, b: Vec3, radius: f32, color: [f32; 3],
        glow: f32, alpha: f32, distance: f32,
    ) {
        let delta = b - a;
        if delta.length_squared() < 1e-8 { return; }
        let direction = delta.normalize();
        let mark = self.mark();
        self.glow_beam(a, b, radius, color, glow, alpha);
        for vertex in &mut self.vertices[mark..] {
            let along = (Vec3::from_array(vertex.pos) * self.scale - a).dot(direction);
            vertex.surface[1] = -2.0 - (distance + along).max(0.0);
        }
    }

    /// Renders a 5x5 3D voxel-pixel arcane temple glyph (inspired by Noita's Holy Mountain
    /// & Emerald Tablet runic holograms). Each active bit in the 25-bit pattern is a tiny
    /// translucent glowing 3D voxel cube floating in world space.
    pub fn temple_glyph(
        &mut self,
        c: Vec3,
        rot: Quat,
        glyph: u32,
        pixel: f32,
        color: [f32; 3],
        glow: f32,
        alpha: f32,
    ) {
        const GLYPHS: [u32; 8] = [
            // 0: Solar Eye / Spark Sigil
            0b01110_10101_11111_10101_01110,
            // 1: Sanctum Cross / Vigour Rune
            0b00100_01110_11011_01110_00100,
            // 2: Frost Crown / Crystalline Lattice
            0b10101_01110_11111_01110_10101,
            // 3: Void Spiral / Rift Sigil
            0b11110_10001_10111_10000_01111,
            // 4: Alchemical Chalice / Touch of Gold
            0b10001_11011_01110_00100_01110,
            // 5: Twin Fork / Bifurcate Glyph
            0b10001_11011_01110_00100_00100,
            // 6: Hourglass / Rapid Flux Glyph
            0b11111_01010_00100_01010_11111,
            // 7: Temple Pillar / Sovereign Crown
            0b10101_11111_01110_01010_11111,
        ];
        let bits = GLYPHS[(glyph as usize) % GLYPHS.len()];
        let step = pixel * 1.18;
        let cube = Vec3::new(pixel, pixel, pixel * 0.65);
        let prev = self.alpha;
        self.alpha = alpha;
        for row in 0..5 {
            for col in 0..5 {
                let bit = 24 - (row * 5 + col);
                if (bits >> bit) & 1 != 0 {
                    let offset =
                        Vec3::new((col as f32 - 2.0) * step, (2.0 - row as f32) * step, 0.0);
                    let is_center = row == 2 && col == 2;
                    let c_tint = if is_center {
                        [
                            (color[0] * 1.25).min(1.0),
                            (color[1] * 1.25).min(1.0),
                            (color[2] * 1.25).min(1.0),
                        ]
                    } else {
                        color
                    };
                    self.cuboid(
                        c + rot * offset,
                        cube,
                        rot,
                        c_tint,
                        glow * if is_center { 1.35 } else { 1.0 },
                    );
                }
            }
        }
        self.alpha = prev;
    }
}

thread_local! {
    static SCENE_POOL: std::cell::RefCell<Vec<Vertex3>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Return a finished scene buffer so the next `build` reuses its allocation.
pub fn recycle(vertices: Vec<Vertex3>) {
    SCENE_POOL.with(|pool| *pool.borrow_mut() = vertices);
}

/// Added to `surface.z` of vertices whose `pos` is already relative to the
/// camera (metres / scale). `surface.z` is `kind + 64 * (block + 1)`, so the
/// flag sits far above any block key (64 * 4096); the vertex shader strips it
/// before decoding. Mirrored as `CAMERA_RELATIVE_FLAG` in `world_shader.wgsl`
/// (a test keeps them equal). Exact in f32: integers are exact below 2^24.
const CAMERA_RELATIVE_FLAG: f32 = 262_144.0;

/// How much of a prop to draw at `distance` from the viewer: 1 inside 85% of
/// `range`, falling to 0 at `range`. The one place a draw range is decided;
/// callers skip the prop at 0 and pass the rest to `Model::fade_since`.
pub fn range_fade(distance: f32, range: f32) -> f32 {
    ((range - distance) / (range * 0.15).max(1e-3)).clamp(0.0, 1.0)
}

pub(super) fn share_factory_geometry() -> bool {
    static SHARED: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        std::env::var("VOXEL_REVIEW_UNCACHED_FACTORY_MODELS").as_deref() != Ok("1")
    });
    *SHARED
}

/// Mark vertices as camera-relative (see `CAMERA_RELATIVE_FLAG`).
fn tag_camera_relative(vertices: &mut [Vertex3]) {
    for vertex in vertices {
        vertex.surface[2] += CAMERA_RELATIVE_FLAG;
    }
}

/// Camera-relative overhead Ringworld sky arch: curves upward from the East/West
/// horizons across the zenith with metallic rim rails, biosphere continents/oceans,
/// and a day-clock shadow band.
fn draw_ringworld_arch(mesh: &mut Model, day: &crate::world::DayNightCycle) {
    let mark = mesh.vertices.len();
    let radius = 1150.0_f32;
    let width = 135.0_f32;
    let rim_w = 14.0_f32;
    let segments = 48_usize;
    let sun_phase = day.time_of_day() * std::f32::consts::TAU;
    let a0 = 0.08_f32;
    let a1 = std::f32::consts::PI - 0.08_f32;
    for i in 0..segments {
        let t0 = i as f32 / segments as f32;
        let t1 = (i + 1) as f32 / segments as f32;
        let ang = a0 + (a1 - a0) * (0.5 * (t0 + t1));
        let seg_len = radius * (a1 - a0) / segments as f32 * 1.06;
        // Center of arch sits directly overhead (y = radius * (1 - cos) shifted so ends meet horizon).
        let cx = radius * ang.cos();
        let cy = radius * ang.sin() - 40.0;
        let center = Vec3::new(cx, cy, 0.0);
        // Tangent along the ring arch in the XY plane.
        let rot = Quat::from_rotation_z(ang - std::f32::consts::FRAC_PI_2);

        // Day/night terminator band moving across the far side of the ring.
        let lit = (0.35 + 0.65 * (ang * 2.0 + sun_phase).sin().max(0.0)).clamp(0.18, 1.0);
        let land_wave = (ang * 11.0).sin() * 0.5 + (ang * 23.0).cos() * 0.5;
        let base_col = if land_wave > 0.35 {
            [0.84 * lit, 0.88 * lit, 0.94 * lit] // high cloud/snow band
        } else if land_wave > -0.15 {
            [0.24 * lit, 0.54 * lit, 0.28 * lit] // emerald continent
        } else {
            [0.14 * lit, 0.38 * lit, 0.66 * lit] // deep ocean
        };
        let rim_col = [0.34 * lit + 0.08, 0.37 * lit + 0.08, 0.42 * lit + 0.09];

        // Inner biosphere ribbon.
        mesh.cuboid(center, Vec3::new(seg_len, 4.0, width), rot, base_col, 0.0);
        // North and South metallic retaining rim rails.
        for side in [-1.0_f32, 1.0] {
            let rim_pos = center + Vec3::new(0.0, 0.0, side * (width * 0.5 + rim_w * 0.5));
            mesh.cuboid(rim_pos, Vec3::new(seg_len, 10.0, rim_w), rot, rim_col, 0.0);
        }
    }
    tag_camera_relative(&mut mesh.vertices[mark..]);
}

/// `step_alpha` is `simulation::fixed::drawn_alpha`: stepped bodies are drawn on the camera's timeline.
pub fn build(world: &World, player: &crate::player::Player, day: &crate::world::DayNightCycle, pixel_angle: f32, chunks: &crate::render::ChunkCache, step_alpha: f32) -> Vec<Vertex3> {
    let fleet = &world.vehicles;
    let mut trace = crate::gameplay_trace::Trace::new();
    crate::egui_ui::held_art::sync_tools(held_item::review_bank().unwrap_or(&world.adventure.tool_bank));
    let scale = world.voxel_scale.meters();

    let viewer = player.pos * scale;

    // Reuse last frame's allocation. The scene holds ~400k vertices (orbital
    // anchorages dominate); growing a fresh Vec to that size every frame cost
    // several milliseconds of reallocation and page faults.
    let mut mesh = SCENE_POOL.with(|pool| {
        let mut recycled = std::mem::take(&mut *pool.borrow_mut());
        recycled.clear();
        // Do not construct Model::new first: that allocates 65k vertices only
        // to immediately throw them away when a pooled scene is available.
        if recycled.capacity() == 0 { recycled.reserve(65536); }
        Model::with_vertices(scale, recycled)
    });
    posed::begin_frame();
    trace.mark("scene-prepare");
    highfold_sea::draw(&mut mesh, world, viewer, chunks);
    chest::build(&mut mesh, world, viewer);
    crate::world::hell_gate::appearance::draw(&mut mesh, world, viewer);
    crate::world::adventure::hedrons::draw(&mut mesh, world, viewer);
    aquatic::draw(&mut mesh, world, player.eye(world.voxel_scale) * scale, chunks);
    trace.mark("scene-ground-props");
    crate::manyfold::weave::draw(&mut mesh, world);
    crate::manyfold::undercroft::draw(&mut mesh, world);
    if world.world_type == crate::world::WorldType::Manyfold
        && !engine_worldgen::manyfold::flat_maze(world.generator_version)
    {
        if let Some(socket) = engine_worldgen::manyfold::socket(&world.sample_config()) {
            let up = -engine_worldgen::manyfold::acceleration_for(world.generator_version, socket).normalize_or_zero();
            let q = Quat::from_rotation_arc(Vec3::Y, up);
            let colour = if world.manyfold_weight.opened { [0.28, 0.56, 0.40] } else { [0.65, 0.43, 0.16] };
            mesh.cuboid(socket - up * 0.35, Vec3::new(1.2, 0.25, 1.2), q, [0.22, 0.19, 0.14], 0.0);
            for x in [-0.5, 0.5] { mesh.cuboid(socket + q * Vec3::new(x, -0.12, 0.0), Vec3::new(0.12, 0.4, 1.1), q, colour, 0.0); }
            for z in [-0.5, 0.5] { mesh.cuboid(socket + q * Vec3::new(0.0, -0.12, z), Vec3::new(0.9, 0.4, 0.12), q, colour, 0.0); }
        }
        let c = world.manyfold_weight.position;
        let g = engine_worldgen::manyfold::acceleration_for(world.generator_version, c);
        let up = if g.length_squared() > 1e-4 { -g.normalize() } else { Vec3::Y };
        let q = Quat::from_rotation_arc(Vec3::Y, up);
        mesh.cuboid(c, Vec3::splat(0.4), q, [0.65, 0.43, 0.16], 0.0);
        mesh.cuboid(c, Vec3::new(0.42, 0.12, 0.42), q, [0.22, 0.16, 0.09], 0.0);
    }
    // Skyhooks and stations belong to the home planet's sky, not to other realms.
    trace.mark("scene-realm");
    if !matches!(world.world_type, crate::world::WorldType::Manyfold | crate::world::WorldType::Nether) {
        orbital::build(&mut mesh, world, day, viewer, pixel_angle);
    }
    trace.mark("scene-orbital");
    // Draws nothing unless a foreign body is near; it needs no anchor.
    if world.sample_config().is_planet() || world.sample_config().is_hell() {
        crate::planet::ground_mesh::draw(&mut mesh.vertices, world, player);
    }
    if world.world_type == crate::world::WorldType::Realm(engine_voxel::RealmKind::Ringworld) {
        draw_ringworld_arch(&mut mesh, day);
    }
    network_player::review(&mut mesh,player,world.adventure.time);
    traversal::draw(&mut mesh, player, world.adventure.time);

    let brickwork = |kind| matches!(kind, Kind::CokeBrick | Kind::BlastBrick | Kind::CokeOven | Kind::BlastFurnace);
    let mut masonry = Vec::new();
    let mut machines = Vec::new();
    for (&p, n) in &world.factory.nodes {
        let distance = (p.as_vec3() * scale - viewer).length_squared();
        if distance >= 128.0 * 128.0 {
            continue;
        }
        if brickwork(n.kind) {
            masonry.push((p, n));
        } else {
            machines.push((distance, p, n));
        }
    }
    // Only machinery competes for nearby detail. Opaque masonry needs no
    // distance sort and usually accounts for most nodes in an oven bank.
    machines.sort_by(|a, b| a.0.total_cmp(&b.0));

    let step = factory::step(world);
    transmission::draw_spans(&mut mesh, world, viewer);

    // Items in transit, drawn at the position their real travel time puts them.
    {
        let packet_lag = crate::world::factory::transit::SPEED * crate::simulation::STEP_SECONDS * (1.0 - step_alpha.clamp(0.0, 1.0));
        let packet_time = (world.adventure.time - (1.0 - step_alpha.clamp(0.0, 1.0)) * crate::simulation::STEP_SECONDS).rem_euclid(10000.0);
        let mut moving: Vec<_> = world
            .factory
            .packets
            .iter()
            .map(|k| {
                let at = k.position_at(scale, (k.progress - packet_lag).max(0.0));
                ((at - viewer).length_squared(), k, at)
            })
            .filter(|(d, _, _)| *d < 48.0 * 48.0)
            .collect();
        moving.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, packet, at) in moving.into_iter().take(220) {
            let color = factory::resource_color(packet.item);
            let spin = packet_time * 3.0 + (packet.progress - packet_lag).max(0.0);
            // A full stack reads as a fuller bead.
            let size = 0.15 + 0.07 * (packet.amount as f32 / 64.0).min(1.0);
            mesh.cuboid(
                at,
                Vec3::splat(size),
                Quat::from_rotation_y(spin) * Quat::from_rotation_x(spin * 0.6),
                color,
                0.55,
            );
        }
    }

    let mut detail_slots = 96;
    for (p, n) in machines.into_iter().map(|(_, p, n)| (p, n)).chain(masonry) {
        let o = p.as_vec3() * scale;

        let c = o + Vec3::splat(0.5);
        if crate::world::industry::presentation::machine(&mut mesh,world,p,n,o) { continue; }
        if let Some(skin) = n.skin.filter(|_| !n.kind.conduit() && n.kind.tower_tier().is_none()) {
            // Painted facade: the sample block inside a thin frame of the machine's casing.
            let frame = n.kind.block().color(p);
            mesh.cuboid(c, Vec3::splat(0.94), Quat::IDENTITY, skin.color(p), 0.0);
            for axis in 0..3 {
                for (a, b) in [(-1.0, -1.0), (-1.0, 1.0), (1.0, -1.0), (1.0, 1.0)] {
                    let mut offset = Vec3::splat(0.0);
                    let mut size = Vec3::splat(0.08);
                    offset[(axis + 1) % 3] = a * 0.46;
                    offset[(axis + 2) % 3] = b * 0.46;
                    size[axis] = 1.0;
                    mesh.cuboid(c + offset, size, Quat::IDENTITY, frame, 0.0);
                }
            }
            continue;
        }
        let nearby = (c - viewer).length_squared() <= 38.0 * 38.0;
        let masonry = brickwork(n.kind);
        let detailed = nearby && (masonry || detail_slots > 0);
        if detailed && !masonry {
            detail_slots -= 1;
        }

        let active = n.enabled && matches!(n.status, "Processing" | "Generating");

        let metal = [0.27, 0.33, 0.37];

        let dark = [0.085, 0.11, 0.13];

        if matches!(n.kind, Kind::Pipe | Kind::Cable | Kind::FluidPipe) {
            conduit::draw(&mut mesh, world, p, n, o, step, detailed);
            continue;
        }
        if n.kind.tower_tier().is_some() {
            transmission::draw_tower(&mut mesh, o, n, detailed);
            continue;
        }
        if crate::world::factory::residential::wired_only(n.kind) {
            transmission::draw_service(&mut mesh, o, n);
            continue;
        }

        if !detailed && !masonry {
            // This casing has no moving parts. Share the exact same geometry
            // and colour between all matching machines instead of streaming
            // 36 transformed vertices per machine on each frame.
            let color = n.kind.block().color(p);
            let center = o + Vec3::new(0.5, 0.45, 0.5);
            let size = Vec3::new(0.88, 0.84, 0.88);
            if !share_factory_geometry() {
                mesh.cuboid(center, size, Quat::IDENTITY, color, 0.0);
                continue;
            }
            let surface = mesh.surface_kind;
            let [r, g, b] = color.map(f32::to_bits);
            let range = posed::intern(posed::key(&[0x4641_4354, surface.to_bits(), r, g, b]), || {
                let mut body = Model::with_vertices(1.0, Vec::with_capacity(36));
                body.surface_kind = surface;
                body.cuboid(Vec3::ZERO, size, Quat::IDENTITY, color, 0.0);
                body.vertices
            });
            posed::place(&mut mesh, range, Quat::IDENTITY, center);
            continue;
        }

        // Induction matrix parts: steel casing with glowing seams once formed.
        if matches!(
            n.kind,
            Kind::InductionCasing | Kind::InductionPort | Kind::InductionCell | Kind::InductionProvider
        ) {
            let glow = if n.formed { 1.0 } else { 0.0 };
            match n.kind {
                Kind::InductionCell | Kind::InductionProvider => {
                    let core = if n.kind == Kind::InductionCell {
                        [0.25, 0.85, 1.0]
                    } else {
                        [1.0, 0.75, 0.25]
                    };
                    mesh.cuboid(c, Vec3::splat(0.9), Quat::IDENTITY, dark, 0.0);
                    mesh.cuboid(c, Vec3::splat(0.5), Quat::IDENTITY, core, 0.4 + 1.4 * glow);
                }
                _ => {
                    // Neighbouring casings overlap by 0.004: butted cubes crack
                    // into see-through dots along shared edges, and a 0.996 body
                    // leaves slits. Posts and the seam band stand well clear of
                    // the body (a step under a pixel shimmers as dashes), and the
                    // band stands proud of the posts so the glowing line runs
                    // unbroken across a course.
                    mesh.cuboid(c, Vec3::splat(1.004), Quat::IDENTITY, [0.26, 0.29, 0.32], 0.0);
                    for x in [0.04, 0.96] {
                        for z in [0.04, 0.96] {
                            mesh.cuboid(
                                o + Vec3::new(x, 0.5, z),
                                Vec3::new(0.16, 1.004, 0.16),
                                Quat::IDENTITY,
                                metal,
                                0.0,
                            );
                        }
                    }
                    mesh.cuboid(
                        c,
                        Vec3::new(1.12, 0.05, 1.12),
                        Quat::IDENTITY,
                        [0.25, 0.80, 0.95],
                        0.9 * glow,
                    );
                    if n.kind == Kind::InductionPort {
                        let ring = if n.mode == 0 {
                            [0.30, 0.65, 1.0]
                        } else {
                            [1.0, 0.55, 0.20]
                        };
                        for d in [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z, IVec3::Y] {
                            let f = d.as_vec3();
                            let flat = Vec3::ONE - f.abs();
                            mesh.cuboid(
                                c + f * 0.5,
                                flat * 0.46 + f.abs() * 0.02,
                                Quat::IDENTITY,
                                ring,
                                0.5 + 1.2 * glow,
                            );
                            mesh.cuboid(c + f * 0.505, flat * 0.26 + f.abs() * 0.02, Quat::IDENTITY, dark, 0.0);
                        }
                    }
                }
            }
            continue;
        }

        // Brick multiblocks: coursed brick bodies, no machine plinth. The
        // controller adds its door or tuyere on the outward face, glowing
        // with the hearth temperature.
        if masonry {
            let blast = matches!(n.kind, Kind::BlastBrick | Kind::BlastFurnace);
            let brick = if blast {
                [0.37, 0.31, 0.28]
            } else {
                [0.50, 0.27, 0.17]
            };
            let mortar = if blast {
                [0.19, 0.17, 0.16]
            } else {
                [0.29, 0.24, 0.20]
            };
            let mut faces = 0b11_1111;
            for (side, dir) in factory::DIRS.into_iter().enumerate() {
                let q = p + dir * step;
                if (q.as_vec3() * scale - viewer).length_squared() < 128.0 * 128.0
                    && world.factory.nodes.get(&q).is_some_and(|node| brickwork(node.kind))
                {
                    faces &= !(1 << side);
                }
            }
            if !detailed {
                // Keep window openings and the silhouette of continuous brick
                // walls when their individual mortar courses become too fine.
                if faces != 0 {
                    mesh.cuboid_faces(c, Vec3::ONE, Quat::IDENTITY, brick, 0.0, faces);
                }
                continue;
            }
            if faces == 0 && n.kind.structural() {
                continue;
            }
            mesh.cuboid_faces(c, Vec3::splat(0.996), Quat::IDENTITY, mortar, 0.0, faces);
            for k in 0..4 {
                // Alternate courses differ slightly, as fired bricks do.
                let tone = if k % 2 == 0 { 1.0 } else { 0.9 };
                mesh.cuboid_faces(
                    o + Vec3::new(0.5, 0.125 + k as f32 * 0.25, 0.5),
                    Vec3::new(1.0, 0.215, 1.0),
                    Quat::IDENTITY,
                    [brick[0] * tone, brick[1] * tone, brick[2] * tone],
                    0.0,
                    faces | 0b00_1100,
                );
            }
            if matches!(n.kind, Kind::CokeOven | Kind::BlastFurnace) {
                let f = n.facing.as_vec3();
                let side = Vec3::new(f.z.abs(), 0.0, f.x.abs());
                let depth = f.abs();
                let max = if blast { 1650.0 } else { 1050.0 };
                let heat = ((factory::multiblock::temperature(n) as f32 - 20.0) / max).clamp(0.0, 1.0);
                let ember = [1.0, 0.30 + 0.45 * heat, 0.06 + 0.3 * heat * heat];
                if blast {
                    // Tuyere: an iron collar around a white-hot eye.
                    mesh.beam(c + f * 0.44, c + f * 0.56, 0.21, dark, 0.0);
                    mesh.beam(c + f * 0.55, c + f * 0.58, 0.16, metal, 0.0);
                    mesh.cuboid(
                        c + f * 0.585,
                        side * 0.16 + Vec3::Y * 0.16 + depth * 0.01,
                        Quat::IDENTITY,
                        if heat > 0.05 { ember } else { dark },
                        heat * 3.2,
                    );
                } else {
                    // Arched iron door with a glowing peep slit.
                    mesh.cuboid(
                        c + f * 0.51 - Vec3::Y * 0.05,
                        side * 0.62 + Vec3::Y * 0.72 + depth * 0.04,
                        Quat::IDENTITY,
                        dark,
                        0.0,
                    );
                    mesh.cuboid(
                        c + f * 0.535 + Vec3::Y * 0.12,
                        side * 0.38 + Vec3::Y * 0.07 + depth * 0.02,
                        Quat::IDENTITY,
                        if heat > 0.05 { ember } else { metal },
                        heat * 2.4,
                    );
                    for x in [-0.22, 0.22] {
                        mesh.cuboid(
                            c + f * 0.54 + side * x - Vec3::Y * 0.2,
                            side * 0.05 + Vec3::Y * 0.08 + depth * 0.03,
                            Quat::IDENTITY,
                            metal,
                            0.0,
                        );
                    }
                }
                // Status lamp beside the controller face.
                mesh.cuboid(
                    c + f * 0.52 + side * 0.4 + Vec3::Y * 0.35,
                    Vec3::splat(0.06),
                    Quat::IDENTITY,
                    if !n.formed {
                        [0.42, 0.12, 0.10]
                    } else if active || matches!(n.status, "Coking" | "Smelting") {
                        [0.16, 0.93, 0.56]
                    } else {
                        [0.73, 0.50, 0.17]
                    },
                    if n.formed { 1.0 } else { 0.0 },
                );
            }
            continue;
        }

        if factory::bin::is_bin(n) {
            bin::draw(&mut mesh, o, n, viewer);
            continue;
        }
        if n.kind == Kind::Generator && n.mode == crate::world::adventure::hedrons::TAP_MODE {
            machine_casing::tap_panel(&mut mesh, o, n);
        }
        // Opt-in (AXIOM_MACHINE_STATUS_BAND): voxel status band on the plinth of
        // every machine (authored casings included), from simulation state.
        static STATUS_BAND: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *STATUS_BAND.get_or_init(|| std::env::var_os("AXIOM_MACHINE_STATUS_BAND").is_some()) {
            let (band, glow) = if matches!(
                n.status,
                "No power"
                    | "No power source"
                    | "Unpowered"
                    | "Blocked route"
                    | "No connection"
                    | "Needs cable / power"
                    | "Needs power"
                    | "Output blocked"
                    | "Output full"
                    | "Output Full"
                    | "Tool Broken"
                    | "Seal broken"
                    | "Tank full"
            ) {
                ([0.80, 0.16, 0.12], 0.4)
            } else if active {
                ([0.16, 0.93, 0.56], 0.9)
            } else {
                ([0.73, 0.50, 0.17], 0.0)
            };
            mesh.cuboid(
                o + Vec3::new(0.5, 0.03, 0.5),
                Vec3::new(1.02, 0.06, 1.02),
                Quat::IDENTITY,
                band,
                glow,
            );
            // Output spout on the facing side: shows which way product leaves.
            let fv = n.facing.as_vec3();
            if fv.y == 0.0 {
                mesh.cuboid(
                    o + Vec3::new(0.5, 0.2, 0.5) + fv * 0.54,
                    Vec3::new(0.18, 0.12, 0.18),
                    Quat::IDENTITY,
                    [0.30, 0.31, 0.33],
                    0.0,
                );
                // Input intake on the back side: shows where material enters.
                mesh.cuboid(
                    o + Vec3::new(0.5, 0.2, 0.5) - fv * 0.54,
                    Vec3::new(0.22, 0.16, 0.22),
                    Quat::IDENTITY,
                    [0.45, 0.33, 0.20],
                    0.0,
                );
                // Vent stack on top, offset to the back: darker when idle,
                // warm-glowing while the machine is running.
                mesh.cuboid(
                    o + Vec3::new(0.5, 1.06, 0.5) - fv * 0.3,
                    Vec3::new(0.16, 0.12, 0.16),
                    Quat::IDENTITY,
                    if active { [0.55, 0.30, 0.18] } else { [0.24, 0.25, 0.27] },
                    if active { 0.3 } else { 0.0 },
                );
                // Side conduit strip: lit blue while running, dull when idle.
                let side = Vec3::new(-fv.z, 0.0, fv.x);
                mesh.cuboid(
                    o + Vec3::new(0.5, 0.55, 0.5) + side * 0.52,
                    Vec3::new(0.08, 0.5, 0.08),
                    Quat::IDENTITY,
                    if active { [0.25, 0.60, 0.90] } else { [0.30, 0.31, 0.34] },
                    if active { 0.5 } else { 0.0 },
                );
                // Pipe elbow joining the conduit foot to the back intake.
                mesh.cuboid(
                    o + Vec3::new(0.5, 0.2, 0.5) + side * 0.52 - fv * 0.27,
                    Vec3::new(0.08 + 0.54 * fv.x.abs(), 0.08, 0.08 + 0.54 * fv.z.abs()),
                    Quat::IDENTITY,
                    [0.30, 0.31, 0.34],
                    0.0,
                );
            }
        }
        if let Some(asset) = machine_casing::authored(n, active) {
            machine_casing::draw_authored(&mut mesh, asset, o, n, active, world.adventure.time);
            continue;
        }
        machine_casing::draw(&mut mesh, o, n, active);

        machine_casing::module(&mut mesh, p, o, n, active, world.adventure.time, step);
    }

    trace.mark("scene-factory");
    mesh.surface_kind = AUTHORED_SURFACE;

    world.habitats.models(&mut mesh, viewer, &world.sample_config());
    freight::draw(&mut mesh, world, viewer);
    // The adventure clock on the same timeline as the blended positions.
    let enemy_time = (world.adventure.time - (1.0 - step_alpha) * crate::simulation::STEP_SECONDS).rem_euclid(10000.0);
    for enemy in &world.adventure.enemies {
        let coverage = if enemy.habitat.is_some() {
            range_fade(enemy.pos.distance(viewer), crate::world::habitats::DRAW_M)
        } else {
            // Render-only distance cull: bodies past the draw range add no
            // visible pixels; simulation is untouched.
            range_fade(enemy.pos.distance(viewer), crate::world::habitats::DRAW_M)
        };
        if coverage <= 0.0 { continue; }
        let mark = mesh.mark();
        crate::world::adventure::with_drawn_alpha(step_alpha, || {
            mesh.with_surface_kind(AUTHORED_SURFACE, |mesh| enemy.model(mesh, enemy_time, world))
        });
        enemy.blend_drawn(&mut mesh.vertices[mark..], step_alpha, mesh.scale);
        mesh.fade_since(mark, coverage);
    }
    world.adventure.draw_hurled(&mut mesh, world.voxel_scale.meters(), viewer, step_alpha);
    for (position, velocity) in world.water_stream.droplets() {
        // Render-only distance cull; simulation is untouched.
        if position.distance(viewer) > crate::world::habitats::DRAW_M { continue; }
        let orientation = Quat::from_rotation_arc(Vec3::Y, velocity.try_normalize().unwrap_or(Vec3::Y));
        let drawn_pos = if step_alpha < 1.0 { let shift = -velocity * (crate::simulation::STEP_SECONDS * (1.0 - step_alpha)); if shift.is_finite() { position + shift } else { position } } else { position };
        mesh.cuboid(drawn_pos, Vec3::new(0.10, 0.51, 0.10), orientation, [0.18, 0.53, 0.74], 0.0);
    }
    for companion in world.adventure.companions() {
        // Render-only distance cull; simulation is untouched.
        if companion.pos.distance(viewer) > crate::world::habitats::DRAW_M { continue; }
        let mark = mesh.mark();
        mesh.with_surface_kind(AUTHORED_SURFACE, |mesh| companion.model(mesh, enemy_time, viewer));
        companion.blend_drawn(&mut mesh.vertices[mark..], step_alpha);
    }
    for shot in &world.adventure.projectiles {
        // Render-only distance cull for untethered shots; simulation is untouched.
        if shot.tether().is_none() && shot.pos.distance(viewer) > crate::world::habitats::DRAW_M { continue; }
        if let Some(tether) = shot.tether() {
            let color = tether.color(shot.color());
            let drawn_pos = if step_alpha < 1.0 { let shift = -shot.velocity * (crate::simulation::STEP_SECONDS * (1.0 - step_alpha)); if shift.is_finite() { shot.pos + shift } else { shot.pos } } else { shot.pos };
            let slack = tether.anchor.distance(drawn_pos).min(5.0)
                * if tether.returning { 0.016 } else { 0.048 };
            let path = std::array::from_fn(|i| {
                let t = i as f32 / 6.0;
                tether.anchor.lerp(drawn_pos, t) - Vec3::Y * (4.0 * t * (1.0 - t) * slack)
            });
            mesh.spell_thread(&path, color, tether.returning);
            mesh.orb(drawn_pos, 0.052, color, 1.1);
            mesh.glow_orb(drawn_pos, 0.082, color, 1.2, 0.40);
            continue;
        }
        let shot_mark = mesh.mark();
        let color = shot.color();
        let dir = shot.velocity.normalize_or_zero();
        if let Some(payload) = shot.payload_color() {
            let back = shot.pos - dir * 0.18;
            mesh.glow_orb(back, 0.05, payload, 1.2, 0.45);
        }
        if !shot.hostile && (shot.spell == 10 || shot.spell == 6) {
            mesh.surface_kind = 46.0;
            let spin = enemy_time * if shot.spell == 10 { -0.55 } else { 0.4 };
            let rings = if shot.spell == 10 { 4 } else { 3 };
            for i in 0..rings {
                let a = spin + i as f32 * 1.4;
                let r = if shot.spell == 10 {
                    0.22 - i as f32 * 0.03
                } else {
                    0.16
                };
                let wobble = (enemy_time * 0.8 + i as f32).sin() * 0.015;
                mesh.orb(
                    shot.pos + Vec3::new(a.cos() * r, wobble, a.sin() * r),
                    0.04,
                    color,
                    0.0,
                );
            }
            mesh.surface_kind = AUTHORED_SURFACE;
        }
        if !shot.hostile && shot.spell == 10 {
            mesh.orb(shot.pos, 0.1, [0.08, 0.05, 0.12], 0.3);
            mesh.glow_orb(shot.pos, 0.13, color, 1.4, 0.4);
            for i in 0..4 {
                let a = enemy_time * 0.7 + i as f32 * 1.57;
                let r = 0.18;
                let p = shot.pos + Vec3::new(a.cos() * r, (a * 0.5).sin() * 0.02, a.sin() * r);
                mesh.glow_voxel(
                    p,
                    Vec3::splat(0.02),
                    Quat::IDENTITY,
                    crate::world::adventure::PALETTE_PLUM,
                    1.15,
                    0.45,
                );
            }
        } else {
            let body = (if shot.hostile { 0.13 } else { 0.09 }) * shot.mods.radius.max(0.4);
            let paper = crate::world::adventure::PALETTE_PAPER;
            let hot = [
                (color[0] * 0.62 + paper[0] * 0.38).min(1.0),
                (color[1] * 0.62 + paper[1] * 0.38).min(1.0),
                (color[2] * 0.62 + paper[2] * 0.38).min(1.0),
            ];
            if shot.hostile {
                // A pointed voxel dart communicates incoming travel; no soft orb shell.
                let rotation=Quat::from_rotation_arc(Vec3::Z,if dir.length_squared()>0.5 {dir}else{Vec3::Z});
                mesh.glow_voxel(shot.pos,Vec3::splat(body*0.75),rotation,hot,1.3,0.96);
                mesh.glow_voxel(shot.pos-dir*0.13,Vec3::new(body*0.55,body*0.55,0.24),rotation,color,1.0,0.9);
                mesh.glow_voxel(shot.pos-dir*0.25,Vec3::new(body*0.30,body*0.30,0.08),rotation,color,0.7,0.8);
            } else {
                // Fixed in the flight direction. A spinning ring of beads reads as sparkle.
                let face = if dir.length_squared() > 0.5 { dir } else { Vec3::Z };
                let rot = Quat::from_rotation_arc(Vec3::Z, face);
                match shot.spell {
                    2 | 13 | 81 => {
                        let len = if shot.spell == 13 { 0.36 } else { 0.48 };
                        mesh.glow_voxel(
                            shot.pos,
                            Vec3::new(0.016, 0.016, len),
                            rot,
                            hot,
                            1.15,
                            0.5,
                        );
                        mesh.glow_voxel(
                            shot.pos + face * (len * 0.42),
                            Vec3::new(0.01, 0.01, 0.06),
                            rot,
                            color,
                            0.9,
                            0.38,
                        );
                    }
                    12 | 28 | 82 => {
                        mesh.orb(shot.pos, body * 0.72, hot, 1.15);
                        mesh.glow_orb(shot.pos, body * 1.1, color, 1.2, 0.4);
                        mesh.glow_voxel(
                            shot.pos - face * 0.16 - Vec3::Y * 0.04,
                            Vec3::splat(body * 0.32),
                            Quat::IDENTITY,
                            color,
                            0.85,
                            0.32,
                        );
                    }
                    3 | 85 => {
                        mesh.orb(shot.pos, body * 0.72, hot, 1.25);
                        mesh.glow_orb(shot.pos, body * 1.4, color, 1.15, 0.38);
                    }
                    5 => {
                        for i in 0..3 {
                            let a = i as f32 * 2.094 + shot.pos.x;
                            let p = shot.pos + Vec3::new(a.cos(), 0.02, a.sin()) * 0.055;
                            mesh.glow_voxel(p, Vec3::splat(0.02), Quat::IDENTITY, color, 0.85, 0.38);
                        }
                    }
                    14 | 83 | 86 => {
                        mesh.glow_beam(shot.pos - face * 0.4, shot.pos + face * 0.06, 0.01, color, 1.15, 0.4);
                        mesh.glow_voxel(shot.pos, Vec3::splat(0.014), Quat::IDENTITY, hot, 1.2, 0.45);
                    }
                    0 | 71 | 80 | 87 => {
                        mesh.orb(shot.pos, body * 0.26, hot, 1.2);
                        mesh.glow_beam(shot.pos - face * 0.14, shot.pos, 0.008, color, 0.75, 0.28);
                    }
                    _ => {
                        mesh.orb(shot.pos, body * 0.38, hot, 1.35);
                        mesh.glow_orb(shot.pos, body * 0.9, color, 1.15, 0.4);
                        mesh.glow_voxel(
                            shot.pos - face * 0.16,
                            Vec3::splat(0.014),
                            Quat::IDENTITY,
                            color,
                            0.7,
                            0.28,
                        );
                    }
                }
                if let Some(element) = shot.mods.element {
                    let lift = match element {
                        crate::world::adventure::status::Element::Fire => Vec3::Y * 0.04,
                        crate::world::adventure::status::Element::Frost => Vec3::Y * -0.02,
                        _ => Vec3::ZERO,
                    };
                    mesh.glow_voxel(
                        shot.pos - face * 0.06 + lift,
                        Vec3::splat(0.012),
                        Quat::IDENTITY,
                        element.color(),
                        0.8,
                        0.32,
                    );
                }
            }
        }
        if !shot.hostile && shot.mods.orbit {
            for i in 0..2 {
                let a = enemy_time * 0.7 + i as f32 * std::f32::consts::PI;
                let side = dir.any_orthonormal_vector();
                let up_v = dir.cross(side).normalize_or_zero();
                let sat = shot.pos + (side * a.cos() + up_v * a.sin()) * 0.19;
                mesh.glow_voxel(
                    sat,
                    Vec3::splat(0.032),
                    Quat::from_rotation_y(a),
                    crate::world::adventure::PALETTE_AMBER,
                    1.2,
                    0.42,
                );
            }
        }
        if !shot.hostile && shot.mods.homing {
            let a = enemy_time * 0.6;
            let side = dir.any_orthonormal_vector();
            let up_v = dir.cross(side).normalize_or_zero();
            for i in 0..3 {
                let ang = a + i as f32 * 2.094;
                let p = shot.pos - dir * 0.08 + (side * ang.cos() + up_v * ang.sin()) * 0.11;
                mesh.glow_voxel(
                    p,
                    Vec3::splat(0.020),
                    Quat::IDENTITY,
                    crate::world::adventure::PALETTE_MANA,
                    1.1,
                    0.4,
                );
            }
        }
        // A newly launched friendly bolt can sit less than a metre from the
        // camera and cover an entire distant enemy. Bound its apparent size
        // through geometry, preserving the incoming enemy darts at full size.
        if !shot.hostile {
            let distance = (shot.pos-player.eye(world.voxel_scale)*scale).length();
            let near_scale = (distance/3.0).clamp(0.02,1.0);
            mesh.scale_since(shot_mark,shot.pos,Vec3::splat(near_scale));
        }
        if step_alpha < 1.0 {
            let shift = -shot.velocity * (crate::simulation::STEP_SECONDS * (1.0 - step_alpha)) / mesh.scale;
            if shift.is_finite() {
                for v in &mut mesh.vertices[shot_mark..] {
                    v.pos = (Vec3::from_array(v.pos) + shift).to_array();
                }
            }
        }
    }
    let time = world.adventure.time;
    for (idx, drop) in world.inventory.dropped.iter().enumerate() {
        draw_loose_item(&mut mesh, world, drop.stack, drop.pos, idx, time);
    }
    let shelf_range = 24.0_f32;
    let low = (((viewer.x - shelf_range) / scale).floor() as i32, i32::MIN, i32::MIN);
    let high = (((viewer.x + shelf_range) / scale).ceil() as i32, i32::MAX, i32::MAX);
    for (idx, (&(x, y, z), entry)) in world.block_data.entries.range(low..=high).enumerate() {
        let crate::world::block_data::Entry::Chest(slots) = entry else { continue };
        let Some(stack) = slots.first().copied().flatten() else { continue };
        let cell = glam::IVec3::new(x, y, z);
        let pos = (cell.as_vec3() + Vec3::new(0.5, 1.0, 0.5)) * scale;
        if pos.distance_squared(viewer) <= shelf_range * shelf_range
            && world.chunks.contains_key(&crate::world::chunk_coord_from_world_block(cell))
            && world.get(cell) == crate::material::BlockId::Bookcase
        {
            draw_loose_item(&mut mesh, world, stack, pos, idx, time);
        }
    }
    for (idx, (pos, item)) in crate::world::undercrown::plinth_displays(world).into_iter().enumerate() {
        draw_loose_item(&mut mesh, world, ItemStack::new(item, 1), pos, idx, time);
    }

    crate::world::industry::presentation::draw(&mut mesh, world, viewer);
    crate::tool_effects::draw(&mut mesh, &world.adventure.tool_debris);
    crate::tool_effects::draw_blasts(&mut mesh, &world.adventure.blasts);
    crate::tool_effects::draw_splashes(&mut mesh, &world.adventure.splashes);
    precipitation::draw(&mut mesh, world, player, day, chunks);
    realm_air::draw(&mut mesh, world, player, chunks);
    realm_air::draw_hush(&mut mesh, world, player);
    trace.mark("scene-local-effects");

    for effect in &world.adventure.effects {
        let t = 1.0 - effect.life / effect.total;
        if let Some(normal) = effect.impact_normal {
            if effect.pos.distance_squared(viewer) < 48.0 * 48.0 {
                mesh.spell_impact(effect.pos, normal, effect.color, effect.radius,
                    (1.0 - t).clamp(0.0, 1.0), effect.family);
            }
            continue;
        }
        // Render-only distance cull; simulation is untouched.
        if effect.pos.distance(viewer) > crate::world::habitats::DRAW_M { continue; }

        for i in 0..10 {
            let a = i as f32 * 2.39996 + effect.pos.x * 0.37;

            let travel = t * effect.radius;

            mesh.orb(
                effect.pos
                    + Vec3::new(a.cos(), 0.35 + (i as f32 * 1.7).sin() * 0.65, a.sin())
                        * travel
                        * (0.65 + (i % 3) as f32 * 0.22)
                    - Vec3::Y * t * t * effect.radius * 0.55,
                (0.035 + (i % 3) as f32 * 0.014) * (1.0 - t),
                effect.color,
                2.0 * (1.0 - t),
            );
        }
    }

    let eye = player.eye(world.voxel_scale) * scale;

    let forward = player.forward_dir();

    let right = forward.cross(player.up_dir()).normalize_or_zero();

    let up = right.cross(forward).normalize_or_zero();

    let shell = (world.world_type == crate::world::WorldType::Manyfold
        && !engine_worldgen::manyfold::flat_maze(world.generator_version))
        .then_some(world.generator_version);
    world.adventure.magic_models(&mut mesh, eye, forward, shell,
        crate::world::workshop::has_lanterncap(&world.sample_config()), step_alpha);
    world.portals.circles.draw(&mut mesh, eye);
    let quest = crate::egui_ui::quest_log::marker(world, viewer);
    world.adventure.quest_beacon_models(quest.as_ref(), &mut mesh);

    for rem in &world.adventure.remains {
        // Render-only distance cull; simulation is untouched.
        if rem.pos.distance(viewer) > crate::world::habitats::DRAW_M { continue; }
        if rem.model(&mut mesh, world.adventure.time) { continue; }
        let t = 0.65 - rem.life;

        for i in 0..7 {
            let a = i as f32 * 2.399;

            let drift = Vec3::new(a.cos() * 1.2, 1.5 + (i % 3) as f32 * 0.3, a.sin() * 1.2) * t
                - Vec3::Y * t * t * 4.0;

            mesh.cuboid(
                rem.pos + drift,
                Vec3::splat(0.11 * rem.life / 0.65),
                Quat::from_euler(glam::EulerRot::XYZ, a + t * 5.0, t * 3.0, a),
                if rem.kind == 0 || rem.kind == 3 {
                    [0.43, 0.32, 0.24]
                } else {
                    [0.34, 0.50, 0.53]
                },
                0.25,
            );
        }
    }

    // Everything glued to the camera (tool swing, hand, wand) is authored
    // camera-relative: an absolute f32 position far from the origin quantises
    // to millimetres or worse, which made the hand shimmer. The shader treats
    // vertices tagged `CAMERA_RELATIVE_FLAG` as offsets from the lens and
    // projects them without the view matrix, so no world term may enter: the
    // eye's sub-f32 remainder made the hand jump by a texel-sized step per frame.
    draw_vehicles(&mut mesh, fleet, viewer, scale, step_alpha);
    let viewmodel_mark = mesh.mark();
    mesh.set_surface_kind(AUTHORED_SURFACE);
    let eye = Vec3::ZERO;
    let drawn_gait = (player.viewmodel.gait
        - player.viewmodel.speed
            * crate::simulation::STEP_SECONDS
            * (1.0 - step_alpha.clamp(0.0, 1.0))
            * 1.8)
        .rem_euclid(std::f32::consts::TAU);
    let mut viewmodel = player.viewmodel;
    viewmodel.gait = drawn_gait;
    let hand_view=wand::WandView {eye,forward,right,up,time:enemy_time,
        cast:0.0,spell:[0.0;3],boost:player.movement.boost(),motion:viewmodel};

    // The held wand: styled from the player's atelier choices, idle in the hand
    // and drawn forward when a cast is under way. The tool takes the hand on a swing.
    let pinned = held_item::pinned();
    // Far above a planet the wand is stowed with the hands; see `held_item::stowed`.
    // The command view looks down from above; first-person hands would float at the player's eye.
    let stowed = held_item::stowed(world, player) || crate::egui_ui::command_view::active()
        || crate::dev_panel::engine::hands_hidden();
    if (world.adventure.wand > 0 || player.viewmodel.equip > 0.01)
        && world.adventure.swing() <= 0.0 && !pinned && !stowed {
        let adv = &world.adventure;
        let spell = if adv.casting() { adv.last_cast } else { adv.loadout.slot(adv.loadout.cursor) };
        let held_seed=if adv.wand>0 { adv.loadout.seed } else { player.viewmodel.seed };
        wand_pose::set_fail(adv.failed_cast_recoil());
        wand_pose::set_move_pose(player.viewmodel.move_pose());
        wand_pose::set_cast_cost(adv.last_cast_cost);
        wand_pose::set_rapid_cycle(adv.cast_cooldown() < 0.25);
        wand_pose::set_cast_hold_tick(
            (!adv.cast_ready() && adv.failed_cast_tick.is_none_or(|t| adv.step_tick.saturating_sub(t) > 30))
                .then_some(adv.step_tick),
        );
        wand_pose::set_failed_cast_elapsed(
            adv.failed_cast_tick.map(|t| adv.step_tick.saturating_sub(t)),
        );
        {
            static HELD_SINCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
            use std::sync::atomic::Ordering::Relaxed;
            if adv.casting() || !adv.cast_ready() {
                let s = HELD_SINCE.load(Relaxed);
                let s = if s == u64::MAX || s > adv.step_tick { HELD_SINCE.store(adv.step_tick, Relaxed); adv.step_tick } else { s };
                wand_pose::set_cast_held(Some(adv.step_tick - s + 1));
            } else {
                HELD_SINCE.store(u64::MAX, Relaxed);
                wand_pose::set_cast_held(None);
            }
        }
        if wand_pose::emote_hand_pose_on() {
            static START: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
            use std::sync::atomic::Ordering::Relaxed;
            if crate::local_commands::take_emote_clip().is_some() { START.store(adv.step_tick, Relaxed); }
            let s = START.load(Relaxed);
            let t = adv.step_tick.saturating_sub(s);
            wand_pose::set_emote_elapsed((s != u64::MAX && t < 60).then_some(t));
        }
        let view = wand::WandView {
                eye,
                forward,
                right,
                up,
                time: enemy_time,
                boost: player.movement.boost(),
                motion: viewmodel,
                cast: if adv.casting() {
                    adv.cast_motion().clamp(0.0, 1.0)
                } else {
                    0.0
                },
                spell: wand_sprite::mana_glow(crate::comfort::dim_spell_for_mana(crate::world::adventure::spell_color(spell), adv.mana, adv.max_mana()), adv.mana, adv.max_mana()),
        };
        if crate::world::adventure::wands::is_grimoire(adv.loadout.mode) {
            wand::draw_grimoire(&mut mesh, &view);
        } else {
            let deck = crate::comfort::wand_deck_marks().then(|| {
                let used = adv.loadout.slots.len().min(crate::world::adventure::wands::MAX_SLOTS);
                let _ = used;
                let colours: Vec<[f32; 3]> = (0..crate::world::adventure::wands::MAX_SLOTS)
                    .map(|i| adv.loadout.slot(i))
                    .filter(|&s| s != crate::world::adventure::wands::EMPTY)
                    .map(crate::world::adventure::spell_color)
                    .collect();
                (colours, adv.loadout.cursor)
            });
            wand::set_deck(deck);
            wand::draw(&mut mesh,
                crate::world::adventure::wand_items::style(held_seed, crate::wand_style::current()), &view);
            wand::set_deck(None);
        }
    }
    // Held hotbar items drop away while a wand is drawn; a melee swing takes the hand.
    let swinging = world.adventure.swing() > 0.0;
    if !stowed && held_item::visible(world, player) {
        let held = held_item::displayed(world, player);
        let clip = player.viewmodel.pose(held_item::melee_style(held));
        let mut held_view = held_item::View {
            eye, forward, right, up,
            time: enemy_time,
            sway: player.viewmodel.sway.value,
            gait: drawn_gait,
            speed: player.viewmodel.speed,
            clip,
            lowered: if pinned || swinging { 0.0 } else { player.viewmodel.equip },
            torch_lit: false,
        };
        let holding_torch = held.and_then(|item| item.placeable_block()).is_some_and(|block| block.is_torch());
        if holding_torch {
            let position = held_item::torch_position(world, player, &held_view, false);
            held_view.torch_lit = crate::held_flame_can_burn(world, player, position);
        }
        let placement = match held {
            Some(item) => held_item::draw(&mut mesh, item, &held_view),
            None => held_item::bare_placement(&held_view),
        };
        wayfarer::draw_hand(&mut mesh, &hand_view, placement, player.viewmodel.fingers, clip, holding_torch);
    }
    if let Some(stack) = world.inventory.offhand.filter(|_| !stowed) {
        // Reflect geometry, including winding, to retain front-facing surfaces.
        let start = mesh.vertices.len();
        let mut v = held_item::View { eye, forward, right, up, time: enemy_time,
            sway: player.viewmodel.sway.value, gait: drawn_gait, speed: player.viewmodel.speed,
            clip: Default::default(), lowered: 0.0, torch_lit: false };
        let holding_torch = held_item::offhand_torch(world);
        if holding_torch {
            let position = held_item::torch_position(world, player, &v, true);
            v.torch_lit = crate::held_flame_can_burn(world, player, position);
        }
        let placement = held_item::draw(&mut mesh, stack.item, &v);
        let fingers = fingers::preset(held_item::grip(Some(stack.item)));
        wayfarer::draw_hand(&mut mesh, &hand_view, placement, fingers, v.clip, holding_torch);
        for vertex in &mut mesh.vertices[start..] {
            let p = Vec3::from_array(vertex.pos);
            vertex.pos = (p - right * (2.0 * (p-eye/mesh.scale).dot(right))).to_array();
            let n = Vec3::from_array(vertex.normal);
            vertex.normal = (n - right * (2.0*n.dot(right))).to_array();
        }
        for triangle in mesh.vertices[start..].chunks_exact_mut(3) {
            // Spark corners are expanded in the shader after mirroring their centers.
            if triangle[0].surface[3] != -4.0 {
                triangle.swap(1, 2);
            }
        }
    }
    tag_camera_relative(&mut mesh.vertices[viewmodel_mark..]);
    for vertex in &mut mesh.vertices[viewmodel_mark..] {
        let kind=vertex.surface[2]-CAMERA_RELATIVE_FLAG;
        if (kind == 54.0 || kind == 55.0) && vertex.surface[3] != -4.0 {
            vertex.ao_strength = 2.0 + player.viewmodel.sky;
        }
    }
    posed::end_frame();
    mesh.vertices
}

/// Light thrown by the held wand's head, in metres, for the torch-light list.
pub fn wand_tip_light(
    world: &World,
    player: &crate::player::Player,
    scale: f32,
) -> Option<(Vec3, [f32; 3], f32)> {
    let adv = &world.adventure;
    if adv.wand == 0 || adv.swing() > 0.0 {
        return None;
    }
    let eye = player.eye(world.voxel_scale) * scale;
    let forward = player.forward_dir();
    let right = forward.cross(player.up_dir()).normalize_or_zero();
    let up = right.cross(forward).normalize_or_zero();
    let spell = if adv.casting() { adv.last_cast } else { adv.loadout.slot(adv.loadout.cursor) };
    wand_pose::set_failed_cast_elapsed(
        adv.failed_cast_tick.map(|t| adv.step_tick.saturating_sub(t)),
    );
    Some(wand::tip_light(
        crate::world::adventure::wand_items::style(adv.loadout.seed, crate::wand_style::current()),
        &wand::WandView {
            eye,
            forward,
            right,
            up,
            time: adv.time,
            boost: player.movement.boost(),
            motion: player.viewmodel,
            cast: if adv.casting() {
                adv.cast_motion().clamp(0.0, 1.0)
            } else {
                0.0
            },
            spell: crate::comfort::dim_spell_for_mana(crate::world::adventure::spell_color(spell), adv.mana, adv.max_mana()),
        },
    ))
}

#[cfg(test)]
mod dissolve_tests {
    use super::*;

    #[test]
    fn glow_voxel_dissolve_uses_the_negative_specular_tag() {
        let mut model = Model::new(1.0);
        model.glow_voxel(
            Vec3::ZERO,
            Vec3::splat(0.1),
            Quat::IDENTITY,
            [1.0, 0.5, 0.2],
            2.0,
            0.7,
        );
        assert_eq!(model.vertices.len(), 36);
        assert!(model.vertices.iter().all(|v| v.surface[1] == 0.42));

        model.glow_voxel_with_dissolve(
            Vec3::ZERO,
            Vec3::splat(0.1),
            Quat::IDENTITY,
            [1.0, 0.5, 0.2],
            2.0,
            0.7,
            0.6,
        );
        assert!(model.vertices[36..].iter().all(|v| v.surface[1] == -0.6));
        // The tag is temporary; the next ordinary glow voxel is intact again.
        model.glow_voxel(
            Vec3::ZERO,
            Vec3::splat(0.1),
            Quat::IDENTITY,
            [1.0, 0.5, 0.2],
            2.0,
            0.7,
        );
        assert!(model.vertices[72..].iter().all(|v| v.surface[1] == 0.42));
    }

    #[test]
    fn hand_geometry_can_request_the_skin_material() {
        let mut model = Model::new(1.0);
        model.set_surface_kind(54.0);
        model.cuboid(
            Vec3::ZERO,
            Vec3::splat(0.1),
            Quat::IDENTITY,
            [0.7, 0.5, 0.35],
            0.0,
        );
        assert!(model.vertices.iter().all(|v| v.surface[2] == 54.0));
        assert!(model.vertices.iter().all(|v| v.surface[1] == 0.42));
    }

    /// The viewmodel projection ignores the view matrix, so the hand must not
    /// move when only the eye's sub-f32 remainder changes.
    #[test]
    fn hand_is_rigid_to_the_lens_for_sub_f32_eye_steps() {
        use crate::{fluid::VoxelScalePreset, player::Player, world::{DayNightCycle, World, WorldType}};
        let world = World::with_seed(WorldType::Hills, VoxelScalePreset::OneMeter, 74);
        let day = DayNightCycle::new(0.5, 600.0);
        let hand = |x: f64| {
            let mut player = Player::new();
            player.precise_pos = glam::DVec3::new(x, 80.0, 1_000.0);
            player.pos = player.precise_pos.as_vec3();
            let vertices = build(&world, &player, &day, 0.0005, &crate::render::ChunkCache::new(IVec3::ZERO), 1.0);
            vertices.into_iter().filter(|v| v.surface[2] >= CAMERA_RELATIVE_FLAG).map(|v| v.pos).collect::<Vec<_>>()
        };
        let near = hand(329_440.0);
        let shifted = hand(329_440.013);
        assert!(!near.is_empty() && near.len() == shifted.len(), "hand vertices: {} vs {}", near.len(), shifted.len());
        let drift = near.iter().zip(&shifted)
            .map(|(a, b)| Vec3::from(*a).distance(Vec3::from(*b))).fold(0.0, f32::max);
        assert!(drift < 1e-5, "hand moved {drift} m against the lens for a 13 mm eye step at x = 329 km");
    }

    #[test]
    fn camera_relative_flag_leaves_kind_and_block_key_decodable() {
        // surface.z = kind + 64 * (block + 1); the flag must clear every block key.
        const { assert!(CAMERA_RELATIVE_FLAG >= 64.0 * 4096.0) };
        for z in [0.0_f32, 41.0, 54.0, 55.0, 64.0 * 3.0 + 8.0, 64.0 * 256.0 + 63.0] {
            let mut v = [<Vertex3 as bytemuck::Zeroable>::zeroed()];
            v[0].surface[2] = z;
            tag_camera_relative(&mut v);
            assert!(v[0].surface[2] >= CAMERA_RELATIVE_FLAG);
            assert_eq!(v[0].surface[2] - CAMERA_RELATIVE_FLAG, z);
        }
    }

    #[test]
    fn shader_flag_matches_the_mesh_flag() {
        let shader = include_str!("../shaders/world_shader.wgsl");
        let want = format!("const CAMERA_RELATIVE_FLAG: f32 = {:.1};", CAMERA_RELATIVE_FLAG);
        assert!(shader.contains(&want), "world_shader.wgsl must declare `{want}`");
    }
}

/// A loose item hovering at `pos`: bobbing, turning, with a beacon for
/// notable gear. Used for dropped stacks and Undercrown plinth rewards.
fn draw_loose_item(mesh: &mut Model, world: &World, stack: ItemStack, pos: Vec3, idx: usize, time: f32) {
    use crate::world::inventory::{ArmorTier, Item};
    let phase = time * 2.4 + idx as f32 * 1.13 + pos.x * 0.7;
    let bob = (phase.sin() * 0.055) + 0.06;
    let rot = Quat::from_rotation_y(time * 1.65 + idx as f32 * 0.8)
        * Quat::from_rotation_z((phase * 0.7).cos() * 0.14);
    let (color, emissive, beam_col) = match stack.item {
        Item::Assembled { .. } | Item::Part { .. } => ([0.66,0.67,0.70],0.0,None),
        Item::Cast(_) => ([0.68,0.49,0.31],0.0,None),
        Item::Bucket(_) => ([0.45, 0.60, 0.72], 0.0, None),
        Item::PowerKit(_) => ([0.48, 0.76, 0.88], 0.2, None),
        Item::Block(b) => {
            let c = b.color((pos / world.voxel_scale.meters()).as_ivec3());
            let em = if matches!(
                b,
                crate::material::BlockId::Crystal
                    | crate::material::BlockId::GlowCap
                    | crate::material::BlockId::Lava
            ) {
                1.2
            } else {
                0.0
            };
            (c, em, if em > 0.2 { Some(c) } else { None })
        }
        Item::Weapon(tier) => (
            [0.86, 0.74, 0.36],
            1.4,
            Some(if tier >= 3 {
                [0.98, 0.78, 0.32]
            } else {
                [0.82, 0.68, 0.38]
            }),
        ),
        Item::Armor(_, tier) => {
            let col = match tier {
                ArmorTier::Copper => [0.84, 0.50, 0.28],
                ArmorTier::Steel => [0.54, 0.68, 0.90],
                ArmorTier::Lumen => [0.44, 0.92, 0.98],
                ArmorTier::Kinetic => [0.96, 0.58, 0.22],
                ArmorTier::Ballast => [0.64, 0.43, 0.24],
                ArmorTier::Burner => [0.80, 0.40, 0.18],
                ArmorTier::Induction => [0.28, 0.74, 0.86],
                ArmorTier::Slime => [0.42, 0.78, 0.28],
                ArmorTier::Glider => [0.82, 0.72, 0.45],
                ArmorTier::Survey => [0.26, 0.73, 0.68],
                ArmorTier::Runesight => [0.67, 0.48, 0.93],
                ArmorTier::Electrician => [0.25, 0.92, 0.46],
                ArmorTier::Magnetic => [0.78, 0.26, 0.24],
                ArmorTier::Hazmat => [0.86, 0.78, 0.22],
            };
            (col, 1.1, Some(col))
        }
        Item::Resource(r) => {
            let col = match r {
                0 | 1 => [0.88, 0.52, 0.28],
                2 | 3 => [0.76, 0.80, 0.86],
                4 => [0.86, 0.68, 0.32],
                5 => [0.58, 0.72, 0.94],
                6 | 7 => [0.44, 0.86, 0.98],
                _ => [0.75, 0.58, 0.28],
            };
            (col, 0.65, Some(col))
        }
        Item::Food(_) => ([0.84, 0.52, 0.30], 0.35, None),
        Item::Tool(_) => ([0.68, 0.82, 0.92], 0.9, Some([0.68, 0.82, 0.92])),
        Item::Wand { look, .. } => {
            let center = pos + Vec3::Y * bob;
            if look & crate::world::adventure::wand_items::GRIMOIRE_LOOK != 0 {
                wand::book(mesh, center, rot * Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
                    [0.62, 0.41, 0.72], 0.35);
            } else {
                crate::world::adventure::wand_items::draw_dropped(mesh, center, rot, look);
            }
            return;
        }
    };

    let center = pos + Vec3::Y * bob;
    let copies = if stack.count >= 16 {
        3
    } else if stack.count > 1 {
        2
    } else {
        1
    };
    for c_i in 0..copies {
        let offset = if c_i == 0 {
            Vec3::ZERO
        } else {
            let a = c_i as f32 * 2.1 + time * 0.8;
            Vec3::new(a.cos() * 0.045, c_i as f32 * 0.028, a.sin() * 0.045)
        };
        mesh.cuboid(center + offset, Vec3::splat(0.20), rot, color, emissive);
    }
    // Subtle ground shadow ring + vertical loot beacon for notable gear/resources
    if let Some(bc) = beam_col {
        mesh.glow_voxel(
            center + Vec3::Y * 0.24,
            Vec3::new(0.025, 0.38, 0.025),
            Quat::from_rotation_y(time * 0.9),
            bc,
            2.6,
            0.38,
        );
        let mote_t = (time * 1.4 + idx as f32 * 0.6).fract();
        mesh.glow_voxel(
            center
                + Vec3::new(
                    (phase * 1.5).cos() * 0.08,
                    mote_t * 0.48,
                    (phase * 1.5).sin() * 0.08,
                ),
            Vec3::splat(0.024 * (1.0 - mote_t * 0.5)),
            rot,
            bc,
            3.2,
            0.72 * (1.0 - mote_t),
        );
    }
}

pub fn build_vehicle(mesh: &mut Model, v: &crate::vehicle::Vehicle, scale: f32) {
    use crate::vehicle::VehicleKind;
    match v.kind {
        VehicleKind::Warthog => build_warthog(mesh, v, scale),
        VehicleKind::Ghost => build_ghost(mesh, v, scale),
        VehicleKind::Scorpion => build_scorpion(mesh, v, scale),
        VehicleKind::Banshee => build_banshee(mesh, v, scale),
        VehicleKind::Titan => build_titan(mesh, v, scale),
    }
}

fn finish_world_transform(mesh: &mut Model, mark: usize, rot: Quat, origin_m: Vec3, scale: f32) {
    mesh.rotate_since(mark, Vec3::ZERO, rot);
    let offset_b = origin_m / scale;
    for vert in &mut mesh.vertices[mark..] {
        vert.pos[0] += offset_b.x;
        vert.pos[1] += offset_b.y;
        vert.pos[2] += offset_b.z;
    }
}

/// Build the Halo M12 LRV Warthog 3D model in meter-scaled coordinates.
pub fn build_warthog(mesh: &mut Model, warthog: &crate::vehicle::Vehicle, scale: f32) {
    use crate::vehicle::{SUSPENSION_REST, SUSPENSION_TRAVEL, WHEEL_FL, WHEEL_FR, WHEEL_MOUNTS, WHEEL_RADIUS};

    let origin = warthog.pos * scale;
    let rot = warthog.orientation();
    let mark = mesh.mark();

    let olive = [0.22, 0.29, 0.17];
    let olive_light = [0.30, 0.37, 0.23];
    let olive_trim = [0.16, 0.21, 0.13];
    let gunmetal = [0.14, 0.15, 0.18];
    let dark_steel = [0.08, 0.09, 0.11];
    let chrome = [0.46, 0.49, 0.53];
    let tire_rubber = [0.055, 0.058, 0.064];
    let sidewall = [0.08, 0.085, 0.09];
    let spring_yellow = [0.82, 0.62, 0.14];
    let seat_tan = [0.28, 0.22, 0.15];
    let fuel_red = [0.64, 0.12, 0.10];
    let glass_tint = [0.16, 0.24, 0.30];
    let headlight_col = [1.0, 0.94, 0.80];
    let gauge_cyan = [0.20, 0.86, 0.95];
    let taillight_col = if warthog.braking {
        [1.0, 0.12, 0.08]
    } else {
        [0.65, 0.08, 0.06]
    };
    let taillight_glow = if warthog.braking { 3.6 } else { 1.1 };

    // 1. Ribbed Chassis Pan, Skid Plate & Tubular Bull-Bar + Winch
    mesh.cuboid(Vec3::new(0.0, 0.46, -0.05), Vec3::new(1.52, 0.22, 3.88), Quat::IDENTITY, dark_steel, 0.0);
    mesh.tapered_box(
        Vec3::new(0.0, 0.56, 2.04),
        Vec3::new(1.26, 0.0, 0.62),
        Vec3::new(1.06, 0.0, 0.32),
        0.16,
        Vec3::new(0.0, 0.0, -0.10),
        Quat::from_rotation_x(-0.34),
        gunmetal,
        0.0,
    );
    // Winch spool + tow hooks + heavy bumper
    mesh.cuboid(Vec3::new(0.0, 0.65, 2.34), Vec3::new(1.76, 0.18, 0.20), Quat::IDENTITY, gunmetal, 0.0);
    mesh.cylinder_tapered(Vec3::new(-0.24, 0.68, 2.40), Vec3::new(0.24, 0.68, 2.40), 0.085, 0.085, 10, chrome, 0.0);
    for sx in [-0.62, 0.62] {
        mesh.cuboid(Vec3::new(sx, 0.56, 2.38), Vec3::new(0.08, 0.10, 0.16), Quat::IDENTITY, spring_yellow, 0.0);
    }
    // Bull-bar hoop + fog spot lamps
    for sx in [-0.52, 0.52] {
        mesh.beam(Vec3::new(sx, 0.68, 2.36), Vec3::new(sx * 0.88, 1.00, 2.28), 0.036, dark_steel, 0.0);
        mesh.cylinder_tapered(Vec3::new(sx * 0.52, 0.86, 2.32), Vec3::new(sx * 0.52, 0.86, 2.42), 0.07, 0.075, 10, dark_steel, 0.0);
        mesh.cylinder_tapered(Vec3::new(sx * 0.52, 0.86, 2.41), Vec3::new(sx * 0.52, 0.86, 2.43), 0.055, 0.055, 10, headlight_col, 2.4);
    }
    mesh.beam(Vec3::new(-0.46, 1.00, 2.28), Vec3::new(0.46, 1.00, 2.28), 0.036, dark_steel, 0.0);

    // 2. Sculpted Sloped UNSC Hood, Intake Louvers & Recessed Headlight Pods
    mesh.tapered_box(
        Vec3::new(0.0, 0.89, 1.48),
        Vec3::new(1.48, 0.0, 1.44),
        Vec3::new(1.18, 0.0, 1.24),
        0.30,
        Vec3::new(0.0, 0.0, -0.06),
        Quat::from_rotation_x(0.11),
        olive,
        0.0,
    );
    mesh.tapered_box(
        Vec3::new(0.0, 1.06, 1.42),
        Vec3::new(0.76, 0.0, 0.96),
        Vec3::new(0.60, 0.0, 0.80),
        0.12,
        Vec3::ZERO,
        Quat::from_rotation_x(0.11),
        olive_light,
        0.0,
    );
    // Dark recessed nose grille + dual Warthog slit headlights
    mesh.cuboid(Vec3::new(0.0, 0.82, 2.18), Vec3::new(0.74, 0.16, 0.08), Quat::IDENTITY, dark_steel, 0.0);
    for sx in [-0.56, 0.56] {
        mesh.cuboid(Vec3::new(sx, 0.88, 2.16), Vec3::new(0.26, 0.15, 0.12), Quat::from_rotation_y(sx * 0.14), gunmetal, 0.0);
        mesh.cuboid(Vec3::new(sx, 0.88, 2.22), Vec3::new(0.20, 0.09, 0.04), Quat::from_rotation_y(sx * 0.14), headlight_col, 3.0);
    }

    // 3. Cab Floor, Side Rocker Steps & Angled Flared Wheel Arches
    mesh.cuboid(Vec3::new(0.0, 0.58, -0.05), Vec3::new(1.74, 0.12, 1.76), Quat::IDENTITY, gunmetal, 0.0);
    for sx in [-1.0, 1.0] {
        mesh.cuboid(Vec3::new(sx * 0.89, 0.68, 0.0), Vec3::new(0.20, 0.24, 1.62), Quat::IDENTITY, olive, 0.0);
        mesh.cuboid(Vec3::new(sx * 0.99, 0.54, 0.0), Vec3::new(0.14, 0.06, 1.38), Quat::IDENTITY, dark_steel, 0.0);
    }
    for (sx, sz) in [(-1.0f32, 1.56f32), (1.0, 1.56), (-1.0, -1.56), (1.0, -1.56)] {
        mesh.cuboid(Vec3::new(sx * 0.98, 1.07, sz), Vec3::new(0.46, 0.08, 0.62), Quat::IDENTITY, olive_light, 0.0);
        mesh.cuboid(Vec3::new(sx * 0.98, 0.96, sz + 0.42), Vec3::new(0.44, 0.08, 0.36), Quat::from_rotation_x(0.48), olive_trim, 0.0);
        mesh.cuboid(Vec3::new(sx * 0.98, 0.96, sz - 0.42), Vec3::new(0.44, 0.08, 0.36), Quat::from_rotation_x(-0.48), olive_trim, 0.0);
    }

    // 4. Bucket Seats, Tactical Gauges, Multi-Spoke Steering Wheel & Armored Windshield Frame
    for sx in [-0.46, 0.46] {
        mesh.cuboid(Vec3::new(sx, 0.74, 0.12), Vec3::new(0.50, 0.12, 0.50), Quat::IDENTITY, seat_tan, 0.0);
        mesh.cuboid(Vec3::new(sx, 1.06, -0.14), Vec3::new(0.48, 0.54, 0.13), Quat::from_rotation_x(-0.18), seat_tan, 0.0);
        mesh.cuboid(Vec3::new(sx, 1.40, -0.22), Vec3::new(0.24, 0.20, 0.11), Quat::from_rotation_x(-0.12), dark_steel, 0.0);
    }
    mesh.cuboid(Vec3::new(0.0, 0.78, 0.14), Vec3::new(0.22, 0.22, 0.95), Quat::IDENTITY, dark_steel, 0.0);
    mesh.beam(Vec3::new(0.0, 0.88, 0.24), Vec3::new(0.02, 1.06, 0.26), 0.018, chrome, 0.0);
    mesh.cuboid(Vec3::new(0.0, 1.02, 0.72), Vec3::new(1.52, 0.25, 0.36), Quat::IDENTITY, gunmetal, 0.0);
    mesh.cuboid(Vec3::new(-0.46, 1.08, 0.60), Vec3::new(0.28, 0.11, 0.04), Quat::from_rotation_x(-0.2), gauge_cyan, 1.8);
    mesh.cuboid(Vec3::new(-0.46, 1.10, 0.52), Vec3::new(0.07, 0.07, 0.34), Quat::from_rotation_x(-0.45), dark_steel, 0.0);
    // 10-sided steering wheel hoop + spokes
    let sw_center = Vec3::new(-0.46, 1.19, 0.38);
    let sw_rot = Quat::from_rotation_x(-0.45) * Quat::from_rotation_z(warthog.steer_angle * 1.6);
    let sw_mark = mesh.mark();
    for seg in 0..10 {
        let a = seg as f32 * (std::f32::consts::TAU / 10.0);
        let b = (seg + 1) as f32 * (std::f32::consts::TAU / 10.0);
        mesh.beam(
            sw_center + Vec3::new(a.cos() * 0.17, a.sin() * 0.17, 0.0),
            sw_center + Vec3::new(b.cos() * 0.17, b.sin() * 0.17, 0.0),
            0.022,
            dark_steel,
            0.0,
        );
    }
    mesh.beam(sw_center + Vec3::new(-0.16, 0.0, 0.0), sw_center + Vec3::new(0.16, 0.0, 0.0), 0.018, chrome, 0.0);
    mesh.beam(sw_center, sw_center + Vec3::new(0.0, -0.16, 0.0), 0.018, chrome, 0.0);
    mesh.rotate_since(sw_mark, sw_center, sw_rot);
    // Angled armored windshield brow
    mesh.cuboid(Vec3::new(0.0, 1.38, 0.62), Vec3::new(1.36, 0.34, 0.03), Quat::from_rotation_x(-0.62), glass_tint, 0.0);
    mesh.cuboid(Vec3::new(0.0, 1.18, 0.78), Vec3::new(1.44, 0.08, 0.10), Quat::IDENTITY, olive_trim, 0.0);

    // 5. Tubular Roll Cage + Cross Gussets
    let cage_r = 0.044;
    for sx in [-0.74, 0.74] {
        mesh.beam(Vec3::new(sx, 1.08, 0.82), Vec3::new(sx * 0.90, 1.80, 0.26), cage_r, gunmetal, 0.0);
        mesh.beam(Vec3::new(sx * 0.90, 1.80, 0.26), Vec3::new(sx * 0.90, 1.80, -0.60), cage_r, gunmetal, 0.0);
        mesh.beam(Vec3::new(sx * 0.90, 1.80, -0.60), Vec3::new(sx, 1.08, -0.96), cage_r, gunmetal, 0.0);
        mesh.beam(Vec3::new(sx, 1.08, -0.96), Vec3::new(sx * 0.85, 0.92, -1.98), cage_r, olive, 0.0);
        mesh.beam(Vec3::new(sx * 0.90, 1.76, 0.14), Vec3::new(sx * 0.90, 1.46, 0.48), 0.025, dark_steel, 0.0);
    }
    mesh.beam(Vec3::new(-0.68, 1.80, 0.26), Vec3::new(0.68, 1.80, 0.26), cage_r, gunmetal, 0.0);
    mesh.beam(Vec3::new(-0.68, 1.80, -0.60), Vec3::new(0.68, 1.80, -0.60), cage_r, gunmetal, 0.0);
    mesh.beam(Vec3::new(-0.66, 1.80, -0.18), Vec3::new(0.66, 1.80, -0.18), 0.028, dark_steel, 0.0);

    // 6. Rear Cargo Bed, Stowed Jerry Cans, Taillights & Exhaust Pipes
    mesh.cuboid(Vec3::new(0.0, 0.74, -1.42), Vec3::new(1.56, 0.24, 1.25), Quat::IDENTITY, olive, 0.0);
    mesh.cuboid(Vec3::new(-0.78, 0.96, -1.42), Vec3::new(0.14, 0.28, 1.25), Quat::IDENTITY, olive_light, 0.0);
    mesh.cuboid(Vec3::new(0.78, 0.96, -1.42), Vec3::new(0.14, 0.28, 1.25), Quat::IDENTITY, olive_light, 0.0);
    mesh.cuboid(Vec3::new(-0.60, 0.96, -1.90), Vec3::new(0.22, 0.34, 0.16), Quat::IDENTITY, fuel_red, 0.0);
    mesh.cuboid(Vec3::new(0.60, 0.96, -1.90), Vec3::new(0.22, 0.34, 0.16), Quat::IDENTITY, olive_trim, 0.0);
    mesh.cuboid(Vec3::new(0.0, 0.66, -2.08), Vec3::new(1.70, 0.22, 0.18), Quat::IDENTITY, gunmetal, 0.0);
    mesh.cuboid(Vec3::new(-0.62, 0.82, -2.10), Vec3::new(0.24, 0.11, 0.08), Quat::IDENTITY, taillight_col, taillight_glow);
    mesh.cuboid(Vec3::new(0.62, 0.82, -2.10), Vec3::new(0.24, 0.11, 0.08), Quat::IDENTITY, taillight_col, taillight_glow);
    for sx in [-0.46, 0.46] {
        mesh.cylinder_tapered(Vec3::new(sx, 0.52, -1.98), Vec3::new(sx, 0.48, -2.22), 0.045, 0.055, 8, chrome, 0.0);
    }

    // 7. M41 LAAG 3-Barrel Rotary Chaingun Turret with Swept Shield & Ammo Feed
    let turret_base = Vec3::new(0.0, 0.90, -1.38);
    mesh.cylinder_tapered(turret_base - Vec3::Y * 0.04, turret_base + Vec3::Y * 0.08, 0.42, 0.40, 12, dark_steel, 0.0);
    let t_mark = mesh.mark();
    mesh.cylinder_tapered(turret_base + Vec3::Y * 0.08, turret_base + Vec3::Y * 0.56, 0.15, 0.12, 10, gunmetal, 0.0);
    // Center + angled wing ballistic gunshields
    mesh.cuboid(turret_base + Vec3::new(0.0, 0.66, 0.22), Vec3::new(0.46, 0.52, 0.07), Quat::from_rotation_x(-0.18), olive_light, 0.0);
    for sx in [-1.0, 1.0] {
        mesh.cuboid(
            turret_base + Vec3::new(sx * 0.32, 0.64, 0.12),
            Vec3::new(0.26, 0.48, 0.06),
            Quat::from_rotation_y(sx * -0.45) * Quat::from_rotation_x(-0.14),
            olive,
            0.0,
        );
        mesh.beam(turret_base + Vec3::new(sx * 0.20, 0.48, -0.26), turret_base + Vec3::new(sx * 0.20, 0.66, -0.26), 0.028, dark_steel, 0.0);
    }

    let gun_pivot = turret_base + Vec3::new(0.0, 0.66, 0.06);
    let g_mark = mesh.mark();
    mesh.cuboid(gun_pivot + Vec3::new(0.0, 0.0, 0.14), Vec3::new(0.24, 0.24, 0.48), Quat::IDENTITY, dark_steel, 0.0);
    // Side ammo box + brass feed chute
    mesh.cuboid(gun_pivot + Vec3::new(-0.22, -0.06, 0.12), Vec3::new(0.18, 0.24, 0.30), Quat::IDENTITY, olive_trim, 0.0);
    // Barrel clamp rings rotating with barrels
    let b_mark = mesh.mark();
    for ring_z in [0.58f32, 1.05] {
        mesh.cylinder_tapered(
            gun_pivot + Vec3::new(0.0, 0.0, ring_z),
            gun_pivot + Vec3::new(0.0, 0.0, ring_z + 0.07),
            0.115,
            0.115,
            10,
            chrome,
            0.0,
        );
    }
    for b in 0..3 {
        let a = b as f32 * (std::f32::consts::TAU / 3.0);
        let offset = Vec3::new(a.cos() * 0.072, a.sin() * 0.072, 0.0);
        mesh.cylinder_tapered(
            gun_pivot + offset + Vec3::new(0.0, 0.0, 0.36),
            gun_pivot + offset + Vec3::new(0.0, 0.0, 1.38),
            0.028,
            0.026,
            8,
            gunmetal,
            0.0,
        );
    }
    mesh.rotate_since(b_mark, gun_pivot, Quat::from_rotation_z(warthog.turret_spin));
    if warthog.turret_spin_vel > 12.0 && warthog.primary_cooldown > 0.03 {
        mesh.glow_orb(gun_pivot + Vec3::new(0.0, 0.0, 1.48), 0.16, [1.0, 0.78, 0.28], 4.2, 0.80);
    }
    mesh.rotate_since(g_mark, gun_pivot, Quat::from_rotation_x(warthog.turret_pitch));
    mesh.rotate_since(t_mark, turret_base, Quat::from_rotation_y(warthog.turret_yaw));

    // 8. Articulated Double-Wishbone Suspension, Coil Springs & 16-Sided Cylindrical Off-Road Tires
    //    (4-wheel Warthog steering: rear wheels counter-steer by -0.26x for Halo authenticity)
    for (i, &mount) in WHEEL_MOUNTS.iter().enumerate() {
        let comp = warthog.suspension_compression[i].clamp(0.0, 1.0);
        let drop = (SUSPENSION_REST - comp * SUSPENSION_TRAVEL).clamp(0.08, SUSPENSION_REST);
        let hub = mount - Vec3::new(0.0, drop, 0.0);
        let inner_x = mount.x * 0.42;
        // Upper + lower wishbone A-arms & yellow spring damper strut anchored to hub
        mesh.beam(Vec3::new(inner_x, mount.y + 0.18, mount.z + 0.22), hub + Vec3::Y * 0.06, 0.035, gunmetal, 0.0);
        mesh.beam(Vec3::new(inner_x, mount.y + 0.18, mount.z - 0.22), hub + Vec3::Y * 0.06, 0.035, gunmetal, 0.0);
        mesh.beam(Vec3::new(inner_x, mount.y + 0.02, mount.z), hub - Vec3::Y * 0.06, 0.04, dark_steel, 0.0);
        mesh.cylinder_tapered(Vec3::new(inner_x * 1.15, mount.y + 0.45, mount.z), hub + Vec3::new(-mount.x.signum() * 0.16, 0.08, 0.0), 0.065, 0.055, 8, spring_yellow, 0.0);
        // Brake caliper / axle knuckle
        mesh.cuboid(hub + Vec3::new(-mount.x.signum() * 0.14, 0.0, 0.0), Vec3::new(0.14, 0.18, 0.18), Quat::IDENTITY, gunmetal, 0.0);

        let w_mark = mesh.mark();
        let is_front = i == WHEEL_FL || i == WHEEL_FR;
        let steer = if is_front {
            warthog.steer_angle
        } else {
            -warthog.steer_angle * 0.26
        };
        mesh.detailed_wheel(hub, Quat::IDENTITY, WHEEL_RADIUS, 0.44, tire_rubber, sidewall, olive, chrome);
        mesh.rotate_since(w_mark, hub, Quat::from_rotation_y(steer) * Quat::from_rotation_x(warthog.wheel_spin));
    }

    finish_world_transform(mesh, mark, rot, origin, scale);
}

/// Covenant Type-32 Ghost anti-gravity rapid assault hovercraft.
pub fn build_ghost(mesh: &mut Model, ghost: &crate::vehicle::Vehicle, scale: f32) {
    let origin = ghost.pos * scale;
    let rot = ghost.orientation();
    let mark = mesh.mark();

    let cov_indigo = [0.21, 0.13, 0.43];
    let cov_violet = [0.35, 0.19, 0.58];
    let cov_bright = [0.46, 0.28, 0.72];
    let alloy = [0.11, 0.12, 0.17];
    let plasma_cyan = [0.22, 0.90, 1.0];
    let boost_glow = if ghost.boosting { 5.0 } else { 1.9 };

    // Sleek layered tapered Covenant carapace hull
    mesh.tapered_box(Vec3::new(0.0, 0.68, 0.56), Vec3::new(1.42, 0.0, 1.56), Vec3::new(1.06, 0.0, 1.18), 0.40, Vec3::new(0.0, 0.0, -0.14), Quat::from_rotation_x(0.20), cov_indigo, 0.0);
    mesh.tapered_box(Vec3::new(0.0, 0.88, 0.40), Vec3::new(1.00, 0.0, 1.24), Vec3::new(0.68, 0.0, 0.88), 0.28, Vec3::new(0.0, 0.0, -0.10), Quat::from_rotation_x(0.12), cov_violet, 0.0);
    // Bifurcated nose prow prongs & central energy channel
    for sx in [-1.0, 1.0] {
        mesh.tapered_box(
            Vec3::new(sx * 0.48, 0.50, 1.38),
            Vec3::new(0.46, 0.0, 0.86),
            Vec3::new(0.32, 0.0, 0.62),
            0.22,
            Vec3::new(sx * -0.06, 0.0, 0.08),
            Quat::from_rotation_x(0.30) * Quat::from_rotation_y(sx * -0.14),
            cov_bright,
            0.0,
        );
        mesh.cylinder_tapered(Vec3::new(sx * 0.42, 0.58, 1.10), Vec3::new(sx * 0.42, 0.58, 1.78), 0.06, 0.045, 10, alloy, 0.0);
        mesh.glow_orb(Vec3::new(sx * 0.42, 0.58, 1.82), 0.06, plasma_cyan, 2.8, 0.85);
    }

    // Swept lateral repulsor wings + beveled airfoil fins (sweep back during Boost!)
    let sweep = if ghost.boosting { 0.48 } else { 0.26 };
    for sx in [-1.0, 1.0] {
        mesh.tapered_box(
            Vec3::new(sx * 1.06, 0.62, 0.22),
            Vec3::new(1.26, 0.0, 0.78),
            Vec3::new(1.06, 0.0, 0.56),
            0.16,
            Vec3::new(sx * -0.08, 0.0, -0.08),
            Quat::from_rotation_y(sx * -sweep) * Quat::from_rotation_z(sx * -0.18),
            cov_violet,
            0.0,
        );
        mesh.glow_orb(Vec3::new(sx * 1.54, 0.52, -0.06), if ghost.boosting { 0.22 } else { 0.12 }, plasma_cyan, boost_glow, 0.85);
    }

    // Central anti-grav repulsor core, saddle & upright cowling
    mesh.cylinder_tapered(Vec3::new(0.0, 0.34, 0.36), Vec3::new(0.0, 0.46, 0.36), 0.34, 0.42, 12, alloy, 0.0);
    mesh.glow_orb(Vec3::new(0.0, 0.36, 0.36), 0.24, plasma_cyan, boost_glow, 0.82);
    mesh.cuboid(Vec3::new(0.0, 0.58, -0.45), Vec3::new(0.64, 0.26, 1.24), Quat::IDENTITY, alloy, 0.0);
    mesh.tapered_box(Vec3::new(0.0, 0.86, -0.92), Vec3::new(0.62, 0.0, 0.40), Vec3::new(0.42, 0.0, 0.24), 0.44, Vec3::new(0.0, 0.0, -0.08), Quat::from_rotation_x(-0.28), cov_indigo, 0.0);
    if ghost.boosting {
        mesh.glow_beam(Vec3::new(0.0, 0.62, -1.08), Vec3::new(0.0, 0.62, -2.75), 0.19, [0.35, 0.78, 1.0], 4.5, 0.78);
    }

    finish_world_transform(mesh, mark, rot, origin, scale);
}

/// UNSC M808B Scorpion Main Battle Tank with 4 articulated multi-wheel track bogies & 90mm cannon.
pub fn build_scorpion(mesh: &mut Model, tank: &crate::vehicle::Vehicle, scale: f32) {
    let origin = tank.pos * scale;
    let rot = tank.orientation();
    let mark = mesh.mark();

    let olive_drab = [0.21, 0.27, 0.17];
    let armor_sage = [0.29, 0.35, 0.24];
    let gunmetal = [0.13, 0.14, 0.17];
    let tread_dark = [0.065, 0.068, 0.075];
    let steel = [0.26, 0.28, 0.31];

    // Sculpted UNSC Sloped Main Hull + Rear Turbine Deck
    mesh.tapered_box(Vec3::new(0.0, 0.88, 0.0), Vec3::new(1.90, 0.0, 4.50), Vec3::new(1.66, 0.0, 4.10), 0.54, Vec3::ZERO, Quat::IDENTITY, olive_drab, 0.0);
    mesh.tapered_box(Vec3::new(0.0, 1.20, 0.86), Vec3::new(1.60, 0.0, 2.25), Vec3::new(1.30, 0.0, 1.80), 0.34, Vec3::new(0.0, 0.0, -0.10), Quat::from_rotation_x(0.06), armor_sage, 0.0);
    mesh.cuboid(Vec3::new(0.0, 1.24, -1.45), Vec3::new(1.38, 0.24, 1.35), Quat::IDENTITY, olive_drab, 0.0);
    mesh.cuboid(Vec3::new(0.0, 1.38, -1.55), Vec3::new(1.05, 0.06, 0.88), Quat::IDENTITY, gunmetal, 0.0);
    // Driver canopy dome & optic slit
    mesh.tapered_box(Vec3::new(0.0, 1.40, 0.96), Vec3::new(0.84, 0.0, 0.90), Vec3::new(0.62, 0.0, 0.64), 0.24, Vec3::ZERO, Quat::IDENTITY, gunmetal, 0.0);
    mesh.cuboid(Vec3::new(0.0, 1.42, 1.34), Vec3::new(0.46, 0.08, 0.06), Quat::IDENTITY, [0.20, 0.85, 0.95], 2.2);
    for sx in [-0.58, 0.58] {
        mesh.cuboid(Vec3::new(sx, 1.05, 2.26), Vec3::new(0.24, 0.12, 0.08), Quat::IDENTITY, [1.0, 0.95, 0.82], 2.6);
    }

    // 4 Articulated Track Bogie Pods with Roadwheels, Sprockets & Animated Cleats
    let bogies = [
        (-1.55f32, 1.85f32, 0usize),
        (1.55, 1.85, 1usize),
        (-1.55, -1.85, 2usize),
        (1.55, -1.85, 3usize),
    ];
    for (bx, bz, idx) in bogies {
        let comp = tank.suspension_compression[idx] * 0.22;
        let py = 0.62 + comp;
        mesh.tapered_box(Vec3::new(bx, py + 0.44, bz), Vec3::new(0.96, 0.0, 2.22), Vec3::new(0.82, 0.0, 1.86), 0.26, Vec3::ZERO, Quat::IDENTITY, armor_sage, 0.0);
        // Track belt frame + sloped nose/tail sprockets
        mesh.cuboid(Vec3::new(bx, py, bz), Vec3::new(0.74, 0.56, 1.72), Quat::IDENTITY, tread_dark, 0.0);
        for sz in [-0.86f32, 0.86] {
            mesh.cylinder_tapered(Vec3::new(bx - 0.40, py + 0.04, bz + sz), Vec3::new(bx + 0.40, py + 0.04, bz + sz), 0.28, 0.28, 12, steel, 0.0);
        }
        // 3 cylindrical bogie road wheels per pod
        for wz in [-0.46f32, 0.0, 0.46] {
            mesh.cylinder_tapered(Vec3::new(bx - 0.41, py - 0.12, bz + wz), Vec3::new(bx + 0.41, py - 0.12, bz + wz), 0.22, 0.22, 10, gunmetal, 0.0);
        }
        let phase = (tank.wheel_spin * 0.18).rem_euclid(0.45);
        for c in -2..=2 {
            let cz = bz + c as f32 * 0.40 + (phase - 0.22);
            mesh.cuboid(Vec3::new(bx, py - 0.34, cz), Vec3::new(0.78, 0.06, 0.12), Quat::IDENTITY, steel, 0.0);
        }
        mesh.beam(Vec3::new(bx * 0.50, 0.88, bz * 0.85), Vec3::new(bx, py + 0.20, bz), 0.14, gunmetal, 0.0);
    }

    // Rear Elevated 90mm M512 Smoothbore Cannon Turret
    let t_pivot = Vec3::new(0.0, 1.48, -0.55);
    let t_mark = mesh.mark();
    mesh.cylinder_tapered(t_pivot - Vec3::Y * 0.02, t_pivot + Vec3::Y * 0.16, 0.72, 0.68, 12, gunmetal, 0.0);
    mesh.tapered_box(t_pivot + Vec3::new(0.0, 0.36, -0.05), Vec3::new(1.42, 0.0, 1.75), Vec3::new(1.12, 0.0, 1.42), 0.56, Vec3::new(0.0, 0.0, -0.10), Quat::IDENTITY, armor_sage, 0.0);
    // Turret rear bustle rack + smoke dischargers
    mesh.cuboid(t_pivot + Vec3::new(0.0, 0.42, -0.98), Vec3::new(1.10, 0.32, 0.38), Quat::IDENTITY, olive_drab, 0.0);
    for sx in [-0.70, 0.70] {
        mesh.cylinder_tapered(t_pivot + Vec3::new(sx, 0.42, 0.20), t_pivot + Vec3::new(sx * 1.15, 0.62, 0.45), 0.05, 0.055, 8, gunmetal, 0.0);
    }

    let g_pivot = t_pivot + Vec3::new(0.0, 0.46, 0.50);
    let g_mark = mesh.mark();
    let recoil_z = -tank.cannon_recoil * 0.42;
    mesh.cuboid(g_pivot + Vec3::new(0.0, 0.0, 0.35 + recoil_z * 0.4), Vec3::new(0.46, 0.36, 0.88), Quat::IDENTITY, gunmetal, 0.0);
    // Tapered barrel + bore evacuator collar + slotted muzzle brake
    mesh.cylinder_tapered(g_pivot + Vec3::new(0.0, 0.0, 0.65 + recoil_z), g_pivot + Vec3::new(0.0, 0.0, 1.85 + recoil_z), 0.12, 0.105, 12, olive_drab, 0.0);
    mesh.cylinder_tapered(g_pivot + Vec3::new(0.0, 0.0, 1.85 + recoil_z), g_pivot + Vec3::new(0.0, 0.0, 2.25 + recoil_z), 0.145, 0.145, 12, gunmetal, 0.0);
    mesh.cylinder_tapered(g_pivot + Vec3::new(0.0, 0.0, 2.25 + recoil_z), g_pivot + Vec3::new(0.0, 0.0, 3.45 + recoil_z), 0.095, 0.088, 12, olive_drab, 0.0);
    mesh.cuboid(g_pivot + Vec3::new(0.0, 0.0, 3.55 + recoil_z), Vec3::new(0.28, 0.22, 0.34), Quat::IDENTITY, gunmetal, 0.0);
    if tank.cannon_recoil > 0.65 {
        mesh.glow_orb(g_pivot + Vec3::new(0.0, 0.0, 3.85), 0.48, [1.0, 0.72, 0.22], 5.2, 0.88);
    }
    mesh.rotate_since(g_mark, g_pivot, Quat::from_rotation_x(tank.turret_pitch));
    mesh.rotate_since(t_mark, t_pivot, Quat::from_rotation_y(tank.turret_yaw));

    finish_world_transform(mesh, mark, rot, origin, scale);
}

/// Covenant Type-26 Banshee Ground Support Aircraft.
pub fn build_banshee(mesh: &mut Model, flyer: &crate::vehicle::Vehicle, scale: f32) {
    let origin = flyer.pos * scale;
    let rot = flyer.orientation();
    let mark = mesh.mark();

    let cov_purple = [0.25, 0.12, 0.42];
    let cov_crimson = [0.40, 0.16, 0.40];
    let dark_metal = [0.10, 0.11, 0.16];
    let cyan_glow = [0.22, 0.90, 1.0];
    let emerald_rod = [0.25, 1.0, 0.42];
    let jet_glow = if flyer.boosting { 5.4 } else { 2.2 };

    // Armored curved fuselage & hinged dorsal canopy hatch
    mesh.tapered_box(Vec3::new(0.0, 0.86, 0.35), Vec3::new(1.16, 0.0, 2.40), Vec3::new(0.84, 0.0, 1.86), 0.56, Vec3::new(0.0, 0.0, -0.10), Quat::from_rotation_x(0.08), cov_purple, 0.0);
    mesh.tapered_box(Vec3::new(0.0, 1.16, 0.24), Vec3::new(0.88, 0.0, 1.82), Vec3::new(0.54, 0.0, 1.24), 0.36, Vec3::new(0.0, 0.0, -0.16), Quat::from_rotation_x(0.16), cov_crimson, 0.0);
    // Underslung fuel-rod gun & twin nose plasma blasters
    mesh.cylinder_tapered(Vec3::new(0.0, 0.56, 0.85), Vec3::new(0.0, 0.56, 1.62), 0.12, 0.08, 10, dark_metal, 0.0);
    mesh.glow_orb(Vec3::new(0.0, 0.56, 1.66), 0.13, emerald_rod, 2.6, 0.85);
    for sx in [-0.36, 0.36] {
        mesh.cylinder_tapered(Vec3::new(sx, 0.68, 1.15), Vec3::new(sx, 0.68, 1.72), 0.05, 0.04, 8, dark_metal, 0.0);
    }

    // Swept gull-wing airfoil plates & cylindrical propulsion pods
    for sx in [-1.0, 1.0] {
        mesh.tapered_box(
            Vec3::new(sx * 1.04, 1.04, 0.14),
            Vec3::new(1.22, 0.0, 0.88),
            Vec3::new(1.16, 0.0, 0.68),
            0.12,
            Vec3::new(0.0, 0.0, -0.06),
            Quat::from_rotation_z(sx * 0.24) * Quat::from_rotation_y(sx * -0.18),
            cov_purple,
            0.0,
        );
        mesh.tapered_box(
            Vec3::new(sx * 1.86, 0.82, -0.32),
            Vec3::new(0.95, 0.0, 0.72),
            Vec3::new(0.88, 0.0, 0.52),
            0.11,
            Vec3::ZERO,
            Quat::from_rotation_z(sx * -0.66) * Quat::from_rotation_y(sx * -0.26),
            cov_crimson,
            0.0,
        );
        mesh.cylinder_tapered(Vec3::new(sx * 2.20, 0.48, -0.05), Vec3::new(sx * 2.20, 0.48, -1.04), 0.19, 0.16, 12, dark_metal, 0.0);
        mesh.glow_orb(Vec3::new(sx * 2.20, 0.48, -1.10), if flyer.boosting { 0.24 } else { 0.15 }, cyan_glow, jet_glow, 0.85);
        if flyer.boosting {
            mesh.glow_beam(Vec3::new(sx * 2.20, 0.48, -1.12), Vec3::new(sx * 2.20, 0.48, -3.25), 0.16, cyan_glow, 4.6, 0.80);
        }
    }

    // Tail boom & twin stabilizer fins
    mesh.cylinder_tapered(Vec3::new(0.0, 0.88, -0.75), Vec3::new(0.0, 1.06, -2.42), 0.18, 0.09, 10, cov_purple, 0.0);
    mesh.tapered_box(Vec3::new(0.0, 1.26, -2.26), Vec3::new(1.04, 0.0, 0.58), Vec3::new(0.76, 0.0, 0.40), 0.08, Vec3::ZERO, Quat::IDENTITY, cov_crimson, 0.0);

    finish_world_transform(mesh, mark, rot, origin, scale);
}

/// Titanfall Vanguard-Class Strider Mech with chamfered torso, hydraulics, rocket pod, XO-16 & jump jets.
pub fn build_titan(mesh: &mut Model, titan: &crate::vehicle::Vehicle, scale: f32) {
    let origin = titan.pos * scale;
    let mark = mesh.mark();

    let vanguard_olive = [0.22, 0.30, 0.20];
    let vanguard_light = [0.30, 0.38, 0.26];
    let vanguard_tan = [0.68, 0.48, 0.20];
    let titanium = [0.16, 0.18, 0.21];
    let chrome_rod = [0.46, 0.50, 0.55];
    let dark_joint = [0.085, 0.095, 0.115];
    let optic_cyan = [0.18, 0.94, 1.0];
    let jet_orange = [1.0, 0.56, 0.14];

    if titan.drop_active {
        mesh.glow_beam(Vec3::new(0.0, 1.5, 0.0), Vec3::new(0.0, 22.0, 0.0), 0.85, [1.0, 0.62, 0.18], 5.5, 0.82);
        mesh.glow_orb(Vec3::new(0.0, 0.8, 0.0), 1.35, [1.0, 0.82, 0.38], 5.0, 0.85);
    }
    if titan.impact_flash > 0.02 {
        let r = (1.0 - titan.impact_flash) * 4.5 + 1.2;
        mesh.glow_voxel(
            Vec3::new(0.0, 0.18, 0.0),
            Vec3::new(r * 2.0, 0.14, r * 2.0),
            Quat::IDENTITY,
            [1.0, 0.68, 0.22],
            3.8 * titan.impact_flash,
            0.65 * titan.impact_flash,
        );
    }

    let bob = (titan.stride_phase * 2.0).cos().abs() * 0.12;
    let pelvis_pos = Vec3::new(0.0, 2.05 + bob, 0.0);

    // 1. Sculpted Pelvis & Reverse-Joint Articulated Strider Legs with Hydraulic Pistons & 3-Toe Feet
    mesh.tapered_box(pelvis_pos, Vec3::new(1.04, 0.0, 0.72), Vec3::new(1.24, 0.0, 0.88), 0.44, Vec3::ZERO, Quat::IDENTITY, titanium, 0.0);
    mesh.cuboid(pelvis_pos + Vec3::new(0.0, -0.08, 0.44), Vec3::new(0.42, 0.44, 0.16), Quat::from_rotation_x(0.15), vanguard_olive, 0.0);

    for (sx, phase_off) in [(-0.66f32, 0.0f32), (0.66f32, std::f32::consts::PI)] {
        let s = (titan.stride_phase + phase_off).sin();
        let lift = (titan.stride_phase + phase_off).cos().max(0.0) * 0.35;
        let hip = pelvis_pos + Vec3::new(sx, -0.10, 0.0);
        let knee = hip + Vec3::new(sx * 0.12, -0.90 + lift * 0.4, s * 0.52 + 0.24);
        let ankle = knee + Vec3::new(0.0, -0.88 + lift * 0.5, -0.28 + s * 0.24);
        let foot = Vec3::new(hip.x + sx * 0.12, lift, ankle.z + 0.18);

        // Hip ball joint + heavy chamfered thigh greave + rear hydraulic cylinder
        mesh.cylinder_tapered(hip - Vec3::X * sx.signum() * 0.14, hip + Vec3::X * sx.signum() * 0.14, 0.22, 0.20, 10, dark_joint, 0.0);
        let thigh_mid = (hip + knee) * 0.5;
        let thigh_dir = (knee - hip).normalize();
        let thigh_rot = Quat::from_rotation_arc(Vec3::NEG_Y, thigh_dir);
        mesh.tapered_box(thigh_mid, Vec3::new(0.36, 0.0, 0.38), Vec3::new(0.48, 0.0, 0.52), (knee - hip).length(), Vec3::ZERO, thigh_rot, vanguard_olive, 0.0);
        mesh.beam(hip + Vec3::new(0.0, -0.05, -0.22), knee + Vec3::new(0.0, 0.15, -0.22), 0.065, chrome_rod, 0.0);
        // Knee shield armor + actuator drum
        mesh.cylinder_tapered(knee - Vec3::X * 0.20, knee + Vec3::X * 0.20, 0.19, 0.19, 10, dark_joint, 0.0);
        mesh.tapered_box(knee + Vec3::new(0.0, 0.04, 0.24), Vec3::new(0.30, 0.0, 0.16), Vec3::new(0.38, 0.0, 0.18), 0.36, Vec3::ZERO, Quat::from_rotation_x(-0.18), vanguard_tan, 0.0);
        // Reverse-joint lower shin + twin pistons
        mesh.cylinder_tapered(knee, ankle, 0.18, 0.14, 10, titanium, 0.0);
        mesh.beam(knee + Vec3::new(0.0, -0.10, -0.18), ankle + Vec3::new(0.0, 0.10, -0.18), 0.055, chrome_rod, 0.0);
        // Stabilized 3-toe mech foot
        mesh.cuboid(foot + Vec3::new(0.0, 0.14, 0.0), Vec3::new(0.56, 0.24, 0.64), Quat::IDENTITY, dark_joint, 0.0);
        for tx in [-0.20f32, 0.20] {
            mesh.tapered_box(foot + Vec3::new(tx, 0.10, 0.38), Vec3::new(0.18, 0.0, 0.34), Vec3::new(0.14, 0.0, 0.24), 0.16, Vec3::ZERO, Quat::IDENTITY, titanium, 0.0);
        }
        mesh.cuboid(foot + Vec3::new(0.0, 0.12, -0.36), Vec3::new(0.30, 0.18, 0.26), Quat::IDENTITY, titanium, 0.0);
    }

    // 2. Rotating Vanguard Cockpit Hull, Visor Brow, Triple SERE Optic, Rocket Pod & Jump-Jets
    let t_mark = mesh.mark();
    let torso = pelvis_pos + Vec3::new(0.0, 0.98, 0.05);
    mesh.tapered_box(torso, Vec3::new(1.52, 0.0, 1.32), Vec3::new(1.74, 0.0, 1.50), 1.32, Vec3::ZERO, Quat::IDENTITY, vanguard_olive, 0.0);
    // Sloped frontal chest hatch & vanguard amber stripe
    mesh.tapered_box(torso + Vec3::new(0.0, 0.04, 0.72), Vec3::new(1.16, 0.0, 0.26), Vec3::new(0.96, 0.0, 0.18), 0.92, Vec3::new(0.0, 0.0, -0.06), Quat::from_rotation_x(-0.14), vanguard_tan, 0.0);
    mesh.tapered_box(torso + Vec3::new(0.0, 0.56, 0.42), Vec3::new(1.36, 0.0, 0.78), Vec3::new(1.10, 0.0, 0.54), 0.28, Vec3::new(0.0, 0.0, -0.10), Quat::IDENTITY, vanguard_light, 0.0);
    // Side cheek intake radiators
    for sx in [-0.88, 0.88] {
        mesh.cuboid(torso + Vec3::new(sx, 0.16, 0.18), Vec3::new(0.24, 0.52, 0.68), Quat::IDENTITY, titanium, 0.0);
        mesh.cuboid(torso + Vec3::new(sx * 1.06, 0.16, 0.18), Vec3::new(0.06, 0.36, 0.52), Quat::IDENTITY, dark_joint, 0.0);
    }
    // Recessed titanium bezel + triple glowing SERE optic lens
    mesh.cylinder_tapered(torso + Vec3::new(0.0, 0.22, 0.82), torso + Vec3::new(0.0, 0.22, 0.92), 0.22, 0.19, 12, titanium, 0.0);
    mesh.glow_orb(torso + Vec3::new(0.0, 0.22, 0.94), 0.15, optic_cyan, 4.4, 0.90);
    for sx in [-0.28, 0.28] {
        mesh.glow_orb(torso + Vec3::new(sx, 0.32, 0.85), 0.07, optic_cyan, 3.6, 0.88);
    }

    // Left Shoulder MT-12 Multi-Target 6-Tube Rocket Pod
    let pod_c = torso + Vec3::new(-0.96, 0.88, 0.16);
    let pod_rot = Quat::from_rotation_x(titan.turret_pitch * 0.6);
    let p_mark = mesh.mark();
    mesh.tapered_box(pod_c, Vec3::new(0.56, 0.0, 0.82), Vec3::new(0.48, 0.0, 0.70), 0.46, Vec3::ZERO, Quat::IDENTITY, titanium, 0.0);
    mesh.cuboid(pod_c + Vec3::new(0.0, 0.24, -0.05), Vec3::new(0.42, 0.06, 0.56), Quat::IDENTITY, vanguard_tan, 0.0);
    for rx in [-0.14f32, 0.0, 0.14] {
        for ry in [-0.08f32, 0.08] {
            mesh.cylinder_tapered(pod_c + Vec3::new(rx, ry, 0.36), pod_c + Vec3::new(rx, ry, 0.42), 0.055, 0.055, 8, dark_joint, 0.0);
            mesh.glow_orb(pod_c + Vec3::new(rx, ry, 0.43), 0.036, [0.95, 0.28, 0.14], 1.8, 0.8);
        }
    }
    mesh.rotate_since(p_mark, pod_c, pod_rot);

    // Dorsal VTOL Jump-Jet Thruster Pack with Vectored Exhaust Bells
    mesh.tapered_box(torso + Vec3::new(0.0, 0.18, -0.82), Vec3::new(1.22, 0.0, 0.48), Vec3::new(0.98, 0.0, 0.36), 0.90, Vec3::ZERO, Quat::IDENTITY, titanium, 0.0);
    for jx in [-0.38, 0.38] {
        mesh.cylinder_tapered(
            torso + Vec3::new(jx, -0.18, -0.86),
            torso + Vec3::new(jx * 1.12, -0.44, -0.96),
            0.14,
            0.22,
            10,
            dark_joint,
            0.0,
        );
        if titan.boosting || !titan.wheel_grounded[0] {
            mesh.glow_beam(
                torso + Vec3::new(jx * 1.12, -0.44, -0.96),
                torso + Vec3::new(jx * 1.25, -1.55, -1.38),
                0.18,
                jet_orange,
                4.8,
                0.85,
            );
        }
    }

    // Articulated Pauldrons, Hydraulic Forearms & XO-16A2 Chaingun Rifle
    let gun_pivot = torso + Vec3::new(1.02, 0.16, 0.15);
    let g_mark = mesh.mark();
    mesh.tapered_box(gun_pivot + Vec3::new(0.12, 0.28, 0.0), Vec3::new(0.52, 0.0, 0.56), Vec3::new(0.42, 0.0, 0.46), 0.48, Vec3::ZERO, Quat::from_rotation_z(-0.18), vanguard_olive, 0.0);
    mesh.cuboid(gun_pivot + Vec3::new(0.14, 0.44, 0.0), Vec3::new(0.32, 0.08, 0.48), Quat::from_rotation_z(-0.18), vanguard_tan, 0.0);
    mesh.cylinder_tapered(gun_pivot, gun_pivot + Vec3::new(0.05, -0.45, 0.65), 0.15, 0.13, 10, dark_joint, 0.0);
    // Left forearm reaching foregrip
    mesh.tapered_box(torso + Vec3::new(-1.02, 0.34, 0.0), Vec3::new(0.48, 0.0, 0.52), Vec3::new(0.40, 0.0, 0.42), 0.44, Vec3::ZERO, Quat::from_rotation_z(0.18), vanguard_olive, 0.0);
    mesh.cylinder_tapered(torso + Vec3::new(-0.98, 0.15, 0.0), gun_pivot + Vec3::new(-0.24, -0.38, 1.05), 0.14, 0.12, 10, dark_joint, 0.0);
    // Sculpted XO-16 receiver, carry handle, drum magazine, ventilated shroud & muzzle brake
    let rec_z = -titan.cannon_recoil * 0.16;
    mesh.cuboid(gun_pivot + Vec3::new(-0.05, -0.35, 0.95 + rec_z), Vec3::new(0.30, 0.38, 1.42), Quat::IDENTITY, titanium, 0.0);
    mesh.cuboid(gun_pivot + Vec3::new(-0.05, -0.08, 0.88 + rec_z), Vec3::new(0.14, 0.16, 0.68), Quat::IDENTITY, dark_joint, 0.0);
    mesh.cylinder_tapered(gun_pivot + Vec3::new(-0.28, -0.42, 0.85 + rec_z), gun_pivot + Vec3::new(-0.08, -0.42, 0.85 + rec_z), 0.22, 0.22, 12, vanguard_olive, 0.0);
    mesh.cylinder_tapered(gun_pivot + Vec3::new(-0.05, -0.32, 1.62 + rec_z), gun_pivot + Vec3::new(-0.05, -0.32, 2.28 + rec_z), 0.11, 0.095, 10, dark_joint, 0.0);
    mesh.cylinder_tapered(gun_pivot + Vec3::new(-0.05, -0.32, 2.28 + rec_z), gun_pivot + Vec3::new(-0.05, -0.32, 2.74 + rec_z), 0.068, 0.065, 10, chrome_rod, 0.0);
    mesh.cuboid(gun_pivot + Vec3::new(-0.05, -0.32, 2.78 + rec_z), Vec3::new(0.16, 0.18, 0.22), Quat::IDENTITY, titanium, 0.0);
    if titan.cannon_recoil > 0.35 {
        mesh.glow_orb(gun_pivot + Vec3::new(-0.05, -0.32, 2.94), 0.20, [1.0, 0.78, 0.28], 4.5, 0.82);
    }
    mesh.rotate_since(g_mark, gun_pivot, Quat::from_rotation_x(titan.turret_pitch));
    mesh.rotate_since(t_mark, pelvis_pos, Quat::from_rotation_y(titan.turret_yaw));

    finish_world_transform(mesh, mark, Quat::from_rotation_y(titan.yaw), origin, scale);
}

/// Render live kinetic, plasma, tank-shell, fuel-rod, and micro-rocket ordnance.
pub fn build_projectile(mesh: &mut Model, proj: &crate::vehicle::VehicleProjectile, scale: f32) {
    use crate::vehicle::ProjectileKind;
    let head = proj.pos * scale;
    let dir = (proj.vel * scale).normalize_or_zero();
    match proj.kind {
        ProjectileKind::ChaingunTracer => {
            mesh.glow_beam(head - dir * 1.85, head + dir * 0.25, 0.042, [1.0, 0.82, 0.32], 4.2, 0.86);
        }
        ProjectileKind::PlasmaBolt => {
            mesh.glow_orb(head, 0.13, [0.22, 0.90, 1.0], 4.8, 0.90);
            mesh.glow_beam(head - dir * 1.35, head, 0.075, [0.16, 0.62, 1.0], 3.8, 0.72);
        }
        ProjectileKind::TankShell => {
            mesh.glow_orb(head, 0.22, [1.0, 0.86, 0.42], 5.2, 0.92);
            mesh.glow_beam(head - dir * 2.8, head, 0.12, [1.0, 0.48, 0.12], 4.4, 0.78);
        }
        ProjectileKind::FuelRod => {
            mesh.glow_orb(head, 0.24, [0.28, 1.0, 0.38], 5.0, 0.92);
            mesh.glow_beam(head - dir * 2.1, head, 0.13, [0.18, 0.88, 0.30], 4.0, 0.75);
        }
        ProjectileKind::MicroRocket => {
            mesh.beam(head - dir * 0.45, head + dir * 0.20, 0.06, [0.22, 0.24, 0.26], 0.0);
            mesh.glow_beam(head - dir * 1.65, head - dir * 0.42, 0.085, [1.0, 0.58, 0.16], 4.4, 0.80);
        }
    }
}

/// Armored Spartan / Pilot character model (animated walk cycle, seated vehicle pose, or turret gunner pose).
#[allow(clippy::too_many_arguments)]

pub fn build_spartan(
    mesh: &mut Model,
    feet_world_m: Vec3,
    yaw: f32,
    pitch: f32,
    walk_phase: f32,
    seated: bool,
    turret_gunner: bool,
    armor: [f32; 3],
) {
    let undersuit = [0.085, 0.095, 0.115];
    let armor_hi = armor.map(|c| (c * 1.18).min(1.0));
    let armor_lo = armor.map(|c| c * 0.76);
    let visor_gold = [1.0, 0.78, 0.18];
    let weapon_metal = [0.14, 0.16, 0.18];

    let mark = mesh.mark();
    let prev_kind = mesh.surface_kind;
    let prev_r = mesh.pbr_roughness;
    let prev_m = mesh.pbr_metallic;
    mesh.surface_kind = VEHICLE_PBR_SURFACE;
    mesh.pbr_roughness = 0.42;
    mesh.pbr_metallic = 0.45;
    let swing = if seated || turret_gunner { 0.0 } else { walk_phase.sin() * 0.55 };

    // Articulated Thighs, Kneepads, Armored Greaves & Boots
    for (sx, s_sign) in [(-0.14f32, 1.0f32), (0.14f32, -1.0f32)] {
        if seated {
            let hip = Vec3::new(sx, 0.78, 0.0);
            let knee = Vec3::new(sx * 1.12, 0.72, 0.36);
            let boot = Vec3::new(sx * 1.12, 0.30, 0.44);
            mesh.cylinder_tapered(hip, knee, 0.105, 0.092, 8, armor, 0.0);
            mesh.cuboid(knee + Vec3::new(0.0, 0.02, 0.05), Vec3::new(0.14, 0.14, 0.08), Quat::IDENTITY, armor_hi, 0.0);
            mesh.cylinder_tapered(knee, boot, 0.092, 0.082, 8, armor, 0.0);
            mesh.cuboid(boot + Vec3::new(0.0, -0.02, 0.05), Vec3::new(0.15, 0.11, 0.24), Quat::IDENTITY, undersuit, 0.0);
        } else {
            let leg_swing = swing * s_sign;
            let hip = Vec3::new(sx, 0.88, 0.0);
            let knee = Vec3::new(sx, 0.48, leg_swing * 0.22);
            let boot = Vec3::new(sx, 0.10, leg_swing * 0.36);
            mesh.cylinder_tapered(hip, knee, 0.105, 0.092, 8, armor, 0.0);
            mesh.cuboid(knee + Vec3::new(0.0, 0.0, 0.07), Vec3::new(0.14, 0.13, 0.06), Quat::IDENTITY, armor_hi, 0.0);
            mesh.cylinder_tapered(knee, boot, 0.092, 0.082, 8, armor, 0.0);
            mesh.cuboid(boot + Vec3::new(0.0, -0.04, 0.04), Vec3::new(0.16, 0.11, 0.25), Quat::IDENTITY, undersuit, 0.0);
        }
    }

    // MJOLNIR Belt, Chamfered Chestplate & Dorsal Thruster Pack
    mesh.cuboid(Vec3::new(0.0, 0.89, 0.0), Vec3::new(0.39, 0.18, 0.25), Quat::IDENTITY, undersuit, 0.0);
    mesh.tapered_box(Vec3::new(0.0, 1.22, 0.0), Vec3::new(0.42, 0.0, 0.26), Vec3::new(0.50, 0.0, 0.30), 0.46, Vec3::ZERO, Quat::IDENTITY, armor, 0.0);
    mesh.tapered_box(Vec3::new(0.0, 1.27, 0.15), Vec3::new(0.36, 0.0, 0.08), Vec3::new(0.42, 0.0, 0.10), 0.26, Vec3::ZERO, Quat::IDENTITY, armor_hi, 0.0);
    mesh.tapered_box(Vec3::new(0.0, 1.24, -0.17), Vec3::new(0.30, 0.0, 0.14), Vec3::new(0.34, 0.0, 0.12), 0.34, Vec3::ZERO, Quat::IDENTITY, armor_lo, 0.0);

    // Sculpted Mark VI Helmet, Sun Visor Brim & Recessed Gold Visor
    let head = Vec3::new(0.0, 1.60, 0.02);
    let h_mark = mesh.mark();
    mesh.tapered_box(head, Vec3::new(0.28, 0.0, 0.30), Vec3::new(0.24, 0.0, 0.26), 0.29, Vec3::ZERO, Quat::IDENTITY, armor, 0.0);
    mesh.cuboid(head + Vec3::new(0.0, 0.12, 0.11), Vec3::new(0.27, 0.06, 0.16), Quat::from_rotation_x(-0.15), armor_hi, 0.0);
    // Reflective metallic gold MJOLNIR visor (real PBR gold reflection, not flat yellow glow!)
    mesh.with_pbr(0.14, 0.96, |m| {
        m.tapered_box(head + Vec3::new(0.0, 0.02, 0.14), Vec3::new(0.22, 0.0, 0.06), Vec3::new(0.24, 0.0, 0.05), 0.12, Vec3::ZERO, Quat::IDENTITY, visor_gold, 0.0);
    });
    mesh.cuboid(head + Vec3::new(0.0, -0.09, 0.13), Vec3::new(0.18, 0.08, 0.09), Quat::IDENTITY, armor_lo, 0.0);
    mesh.rotate_since(h_mark, head, Quat::from_rotation_x((-pitch).clamp(-0.6, 0.6)));

    // Sculpted Pauldrons, Upper Arms & Forearms
    for (sx, s_sign) in [(-0.30f32, -1.0f32), (0.30f32, 1.0f32)] {
        let shoulder = Vec3::new(sx, 1.38, 0.0);
        let hand = if seated || turret_gunner {
            Vec3::new(sx * 0.72, 1.18, 0.40)
        } else {
            Vec3::new(sx * 0.66, 1.08, 0.28 + swing * s_sign * 0.18)
        };
        let elbow = (shoulder + hand) * 0.5 + Vec3::new(sx * 0.14, -0.06, -0.06);
        mesh.tapered_box(shoulder + Vec3::new(sx.signum() * 0.03, 0.02, 0.0), Vec3::new(0.18, 0.0, 0.22), Vec3::new(0.14, 0.0, 0.18), 0.18, Vec3::ZERO, Quat::from_rotation_z(-sx.signum() * 0.22), armor_hi, 0.0);
        mesh.cylinder_tapered(shoulder, elbow, 0.072, 0.065, 8, undersuit, 0.0);
        mesh.cylinder_tapered(elbow, hand, 0.078, 0.068, 8, armor, 0.0);
    }
    if !seated && !turret_gunner {
        // Carried BR55 Battle Rifle with shroud, optic & barrel
        mesh.cuboid(Vec3::new(0.08, 1.12, 0.34), Vec3::new(0.07, 0.12, 0.44), Quat::from_rotation_y(-0.2), weapon_metal, 0.0);
        mesh.cylinder_tapered(Vec3::new(0.06, 1.14, 0.52), Vec3::new(0.02, 1.16, 0.80), 0.024, 0.020, 8, weapon_metal, 0.0);
    }

    let scale = mesh.scale;
    // Heroic Spartan II/III scale (~2.08 m tall)
    mesh.scale_since(mark, Vec3::ZERO, Vec3::splat(1.16));
    finish_world_transform(mesh, mark, Quat::from_rotation_y(yaw), feet_world_m, scale);
    mesh.surface_kind = prev_kind;
    mesh.pbr_roughness = prev_r;
    mesh.pbr_metallic = prev_m;
}


/// Armor tint for the local player's avatar while seated in a vehicle.
const LOCAL_ARMOR_TINT: [f32; 3] = [0.42, 0.48, 0.36];

/// Vehicles, ordnance and the local avatar when seated. Drawn in world space,
/// before the camera-relative viewmodel pass.
fn draw_vehicles(mesh: &mut Model, fleet: &crate::vehicle::VehicleFleet, viewer: Vec3, scale: f32, step_alpha: f32) {
    use crate::vehicle::{LOCAL_OFFLINE_PEER_ID, SeatRole, VehicleKind};
    const DRAW_RANGE_SQ: f32 = 380.0 * 380.0;
    let lag = crate::simulation::STEP_SECONDS * (1.0 - step_alpha.clamp(0.0, 1.0));
    for v in &fleet.vehicles {
        if (v.pos * scale - viewer).length_squared() < DRAW_RANGE_SQ {
            let mark = mesh.mark();
            mesh.with_pbr(0.42, 0.40, |m| build_vehicle(m, v, scale));
            if lag > 0.0 {
                let shift = -v.vel * lag;
                if shift.is_finite() {
                    for vert in &mut mesh.vertices[mark..] {
                        vert.pos = (Vec3::from_array(vert.pos) + shift).to_array();
                    }
                }
            }
        }
    }
    for proj in &fleet.projectiles {
        if (proj.pos * scale - viewer).length_squared() < DRAW_RANGE_SQ {
            let mark = mesh.mark();
            build_projectile(mesh, proj, scale);
            if lag > 0.0 {
                let shift = -proj.vel * lag;
                if shift.is_finite() {
                    for vert in &mut mesh.vertices[mark..] {
                        vert.pos = (Vec3::from_array(vert.pos) + shift).to_array();
                    }
                }
            }
        }
    }
    let Some((vi, si)) = fleet.find_occupant(LOCAL_OFFLINE_PEER_ID) else {
        return;
    };
    let v = &fleet.vehicles[vi];
    let enclosed = matches!(
        (v.kind, v.seats[si].role),
        (VehicleKind::Banshee, _) | (VehicleKind::Titan, SeatRole::Driver) | (VehicleKind::Scorpion, SeatRole::Driver)
    );
    if enclosed {
        return;
    }
    let standing_gunner = v.kind == VehicleKind::Warthog && v.seats[si].role == SeatRole::Gunner;
    let avatar_yaw = if standing_gunner { v.yaw + v.turret_yaw } else { v.yaw };
    let seat_world_m = v.seat_world_pos(si, scale) * scale;
    let mark = mesh.mark();
    build_spartan(
        mesh,
        seat_world_m - Vec3::new(0.0, if standing_gunner { 0.88 } else { 0.52 }, 0.0),
        avatar_yaw,
        0.0,
        0.0,
        !standing_gunner,
        standing_gunner,
        LOCAL_ARMOR_TINT,
    );
    if lag > 0.0 {
        let shift = -v.vel * lag;
        if shift.is_finite() {
            for vert in &mut mesh.vertices[mark..] {
                vert.pos = (Vec3::from_array(vert.pos) + shift).to_array();
            }
        }
    }
}
