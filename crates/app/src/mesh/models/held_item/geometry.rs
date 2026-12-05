//! Held cube, torch, pan and sprite meshes in the grip frame.
use super::*;

pub(super) struct Out<'a> {
    pub(super) m: &'a mut Model,
    pub(super) centre: Vec3,
    pub(super) rotation: Quat,
}

impl Out<'_> {
    pub(super) fn quad(&mut self, corners: [Vec3; 4], normal: Vec3, color: [f32; 3], glow: f32) {
        let surface = if glow > 0.0 { [0.48, 0.42, GLOW_KIND, glow] } else { [0.48, 0.42, KIND, 0.2] };
        self.face(corners, normal, color, surface);
    }

    fn face(&mut self, corners: [Vec3; 4], normal: Vec3, color: [f32; 3], surface: [f32; 4]) {
        let world = corners.map(|c| (self.centre + self.rotation * c) / self.m.scale);
        let n = self.rotation * normal;
        let order = if (world[1] - world[0]).cross(world[2] - world[0]).dot(n) > 0.0 { [0, 1, 2, 0, 2, 3] } else { [0, 2, 1, 0, 3, 2] };
        for i in order {
            let surface = if surface[2] == KIND {
                [corners[i].x, corners[i].y, surface[2], surface[3]]
            } else { surface };
            self.m.vertices.push(Vertex3 { pos: world[i].to_array(), color, normal: n.to_array(), surface, ao_strength: 1.0 });
        }
    }

    fn torch_effects(&mut self) {
        use crate::mesh::torch_flame;

        let origin = Vec3::Y * TORCH_FLAME;
        let scale = HELD_TORCH_SCALE;
        let wick = torch_flame::wick();
        for (quads, color, is_wick) in [
            (wick.as_slice(), [1.0, 0.44, 0.16], true),
            (torch_flame::QUADS.as_slice(), [1.0, 0.64, 0.26], false),
        ] {
            for quad in quads {
                let normal = self.rotation * (quad[1] - quad[0]).cross(quad[2] - quad[0]).normalize();
                for i in [0, 1, 2, 0, 2, 3] {
                    let pos = self.centre + self.rotation * (origin + quad[i] * scale);
                    let [x, z, tag] = torch_flame::fuel_surface(quad[i], is_wick);
                    self.m.vertices.push(Vertex3 {
                        pos: (pos / self.m.scale).to_array(),
                        color,
                        normal: normal.to_array(),
                        surface: [x, z, KIND, tag],
                        ao_strength: 1.0,
                    });
                }
            }
        }

        for (spark, seed) in [0.08_f32, 0.24, 0.41, 0.58, 0.76, 0.93].into_iter().enumerate() {
            let angle = spark as f32 * std::f32::consts::TAU / 6.0;
            let offset = Vec3::new(angle.cos() * 0.066, 0.015, angle.sin() * 0.066);
            let center = self.centre + self.rotation * (origin + offset * scale);
            for kind in 0..2 {
                let quad = torch_flame::spark_quad(kind);
                let normal = (quad[1] - quad[0]).cross(quad[2] - quad[0]).normalize();
                for i in [0, 1, 2, 0, 2, 3] {
                    self.m.vertices.push(Vertex3 {
                        pos: (center / self.m.scale).to_array(),
                        color: torch_flame::SPARK_COLOR,
                        normal: normal.to_array(),
                        surface: [seed, scale, KIND, -4.0],
                        ao_strength: (kind * 4 + i + 1) as f32 / 8.0,
                    });
                }
            }
        }
    }


}

pub(super) fn torch_y(world_y: f32) -> f32 {
    (world_y - HELD_GRIP_Y) * HELD_TORCH_SCALE
}

/// The standing torch from `append_torch_mesh`, scaled into the fist.
/// Held and placed torches share the same closed, asymmetric flame tongues.
pub(super) fn torch(out: &mut Out, lit: bool, tier:u8) {
    for face in crate::mesh::torch_flame::body(tier).iter() {
        let corners=face.corners.map(|p| Vec3::new(p.x*HELD_TORCH_SCALE,torch_y(p.y),p.z*HELD_TORCH_SCALE));
        let normal=(corners[1]-corners[0]).cross(corners[2]-corners[0]).normalize_or_zero();
        out.face(corners,normal,face.color,[0.48,0.42,KIND,if face.metal {0.27} else {0.25}]);
    }
    if lit {
        out.torch_effects();
    }
}

pub(super) fn block_glow(block: BlockId) -> f32 {
    if matches!(block, BlockId::Crystal | BlockId::GlowCap | BlockId::Lava) { 1.2 } else { 0.0 }
}

pub(super) fn cube(out: &mut Out, block: BlockId) {
    let h = CUBE_EDGE * 0.5;
    let s = CUBE_EDGE / FACE as f32;
    let glow = block_glow(block);
    // (normal, texel column axis, texel row axis): rows run down the sides and front to back on top.
    let faces = [
        (Vec3::Z, Vec3::X, Vec3::NEG_Y),
        (Vec3::NEG_Z, Vec3::NEG_X, Vec3::NEG_Y),
        (Vec3::X, Vec3::NEG_Z, Vec3::NEG_Y),
        (Vec3::NEG_X, Vec3::Z, Vec3::NEG_Y),
        (Vec3::Y, Vec3::X, Vec3::Z),
        (Vec3::NEG_Y, Vec3::X, Vec3::NEG_Z),
    ];
    for (n, u, w) in faces {
        let top = n.y != 0.0;
        let origin = n * h - u * h - w * h;
        for y in 0..FACE {
            for x in 0..FACE {
                let p = |dx: u32, dy: u32| origin + u * ((x + dx) as f32 * s) + w * ((y + dy) as f32 * s);
                out.quad([p(0, 0), p(1, 0), p(1, 1), p(0, 1)], n, held_art::block_texel(block, top, x, y), glow);
            }
        }
    }
}

// The vertex shader performs the single sRGB decode.
/// The near rim passes through the grip. The upper surface is a recessed bowl.
pub(super) fn pan(out: &mut Out) {
    const SIDES: usize = 12;
    let centre = Vec3::new(-0.084, 0.0, -0.063);
    let point = |i: usize, radius: f32, height: f32| {
        let (sin, cos) = (i as f32 * std::f32::consts::TAU / SIDES as f32).sin_cos();
        centre + Vec3::new(radius * cos, height, radius * sin)
    };
    let profile = [
        (0.058, -0.039),
        (0.105, -0.004),
        (0.105, 0.002),
        (0.095, 0.002),
        (0.055, -0.031),
    ];
    let colors = [[0.30, 0.32, 0.36], [0.52, 0.53, 0.57], [0.67, 0.68, 0.70], [0.41, 0.44, 0.49]];
    for i in 0..SIDES {
        let radial = (point(i, 1.0, 0.0) + point(i + 1, 1.0, 0.0) - 2.0 * centre).normalize();
        for (j, pair) in profile.windows(2).enumerate() {
            let [(r0, y0), (r1, y1)] = [pair[0], pair[1]];
            let normal = (radial * (y1 - y0) + Vec3::Y * (r0 - r1)).normalize();
            out.quad([point(i, r0, y0), point(i + 1, r0, y0),
                point(i + 1, r1, y1), point(i, r1, y1)], normal, colors[j], 0.0);
        }
    }
    for (radius, height, normal, color) in [
        (0.058, -0.039, Vec3::NEG_Y, [0.26, 0.28, 0.32]),
        (0.055, -0.031, Vec3::Y, [0.34, 0.37, 0.41]),
    ] {
        for i in (0..SIDES).step_by(2) {
            out.quad([centre + Vec3::Y * height, point(i, radius, height),
                point(i + 1, radius, height), point(i + 2, radius, height)], normal, color, 0.0);
        }
    }
}

pub(super) fn srgb(v: u8) -> f32 { v as f32 / 255.0 }

fn wood_haft(out: &mut Out, tip: f32, texel: f32, color: [f32; 3]) {
    let cross_section = [
        (-0.32, -0.49), (0.32, -0.49), (0.52, -0.30), (0.52, 0.30),
        (0.32, 0.49), (-0.32, 0.49), (-0.52, 0.30), (-0.52, -0.30),
    ];
    let face_shades = [0.75, 0.71, 0.76, 0.86, 0.93, 0.85, 0.70, 0.67];
    let heel = -4.75 * texel;
    let point = |i: usize, y: f32| {
        let (x, z) = cross_section[i % cross_section.len()];
        Vec3::new(x * texel, y, z * texel)
    };
    for (i, shade) in face_shades.into_iter().enumerate() {
        let normal = (point(i, 0.0) + point(i + 1, 0.0)).normalize();
        out.quad(
            [point(i, heel), point(i + 1, heel), point(i + 1, tip), point(i, tip)],
            normal,
            color.map(|channel| channel * shade),
            0.0,
        );
    }
    for (height, normal) in [(heel, Vec3::NEG_Y), (tip, Vec3::Y)] {
        for i in (0..cross_section.len()).step_by(2) {
            out.quad(
                [Vec3::Y * height, point(i, height), point(i + 1, height), point(i + 2, height)],
                normal,
                color.map(|channel| channel * 0.66),
                0.0,
            );
        }
    }
}

pub(super) fn sprite(out: &mut Out, icon: Icon, grip: &SpriteGrip) {
    let (w, h, mut texels) = held_art::icon_texels(icon);
    let s = grip.texel;
    let mut has_haft = false;
    if grip.shaft && (w, h) == (16, 16)
        && let Some((_, rgb)) = texels[11 * w + 4]
    {
        if matches!(icon, Icon::Hoe) {
            // The hoe's native sheet is a single image. Its head ends at row six.
            texels[7 * w..].fill(None);
            for texel in &mut texels {
                if matches!(texel, Some((0, _))) {
                    *texel = None;
                }
            }
            wood_haft(out, 5.0 * std::f32::consts::SQRT_2 * s, s, rgb.map(srgb));
            has_haft = true;
        } else if let Some(head) = held_art::held_head(icon) {
            texels = head;
            wood_haft(out, 6.0 * std::f32::consts::SQRT_2 * s, s, rgb.map(srgb));
            has_haft = true;
        }
    }
    drop_specks(w, h, &mut texels);
    soften_ink(w, h, &mut texels);
    // Authored sockets can land in a transparent pixel on another material
    // variant. Keep the socket when it already touches art or the modeled haft.
    let mut socket = grip.socket;
    if !has_haft {
        let nearest = texels.iter().enumerate().filter_map(|(i, texel)| {
            texel.as_ref()?;
            let x = (i % w) as f32 + 0.5 - w as f32 * 0.5;
            let y = h as f32 * 0.5 - (i / w) as f32 - 0.5;
            let pixel = Vec3::new(x, y, 0.0);
            let gap = ((pixel - socket).abs() - Vec3::splat(0.5)).max(Vec3::ZERO);
            Some((pixel, gap.length_squared()))
        }).min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((pixel, distance)) = nearest && distance > 0.0 {
            socket = pixel;
        }
    }
    let rotation = out.rotation * Quat::from_rotation_z(grip.align);
    let centre = out.centre - rotation * (socket * s);
    let mut out = Out { m: out.m, centre, rotation };
    let at = |x: i32, y: i32| (x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h).then(|| texels[y as usize * w + x as usize]).flatten();
    let depth = pillow_depths(w, h, &texels, grip.half_depth);
    let depth_at = |x: i32, y: i32| if at(x, y).is_some() { depth[y as usize * w + x as usize] } else { 0.0 };
    let point = |x: f32, y: f32, z: f32| Vec3::new((x - w as f32 * 0.5) * s, (h as f32 * 0.5 - y) * s, z * s);
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let Some((_, rgb)) = at(x, y) else { continue };
            let color = rgb.map(srgb);
            let half_depth = depth_at(x, y);
            let (x0, x1, y0, y1) = (x as f32, x as f32 + 1.0, y as f32, y as f32 + 1.0);
            for z in [half_depth, -half_depth] {
                out.quad([point(x0, y1, z), point(x1, y1, z), point(x1, y0, z), point(x0, y0, z)], Vec3::Z * z.signum(), color, 0.0);
            }
            for (dx, dy, n) in [(-1, 0, Vec3::NEG_X), (1, 0, Vec3::X), (0, -1, Vec3::Y), (0, 1, Vec3::NEG_Y)] {
                // Wall from the neighbour's depth out to this texel's, on both faces.
                let inner = depth_at(x + dx, y + dy);
                if inner >= half_depth { continue; }
                let (a, b) = if dx != 0 {
                    let ex = if dx > 0 { x1 } else { x0 };
                    ((ex, y0), (ex, y1))
                } else {
                    let ey = if dy > 0 { y1 } else { y0 };
                    ((x0, ey), (x1, ey))
                };
                let edge_color = color.map(|channel| channel * 0.90);
                let spans: &[(f32, f32)] = if inner > 0.0 { &[(inner, half_depth), (-half_depth, -inner)] } else { &[(-half_depth, half_depth)] };
                for &(lo, hi) in spans {
                    out.quad([point(a.0, a.1, lo), point(b.0, b.1, lo), point(b.0, b.1, hi), point(a.0, a.1, hi)], n, edge_color, 0.0);
                }
            }
        }
    }
}

/// Lone texels (glints, motes, spores drawn beside an icon) read as sparkle
/// at icon size but as loose cubes floating by the hand once extruded.
pub(super) fn drop_specks(w: usize, h: usize, texels: &mut [Option<(u8, [u8; 3])>]) {
    let filled = |x: i32, y: i32| x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h && texels[y as usize * w + x as usize].is_some();
    let lone: Vec<usize> = (0..w * h).filter(|&i| {
        let (x, y) = ((i % w) as i32, (i / w) as i32);
        filled(x, y) && !(-1..=1).any(|dy| (-1..=1).any(|dx| (dx, dy) != (0, 0) && filled(x + dx, y + dy)))
    }).collect();
    for i in lone {
        texels[i] = None;
    }
}

/// Slot-outline ink (key 0) extruded as near-black material reads as a heavy
/// rim around the held item. Shade each ink texel from its painted neighbours
/// instead, so the silhouette and thin inked details stay but the rim matches
/// the item's own colour.
pub(super) fn soften_ink(w: usize, h: usize, texels: &mut [Option<(u8, [u8; 3])>]) {
    const SHADE: f32 = 0.5;
    let source = texels.to_vec();
    for (i, texel) in texels.iter_mut().enumerate() {
        let Some((0, ink)) = *texel else { continue };
        let (x, y) = ((i % w) as i32, (i / w) as i32);
        let (mut sum, mut n) = ([0.0f32; 3], 0.0);
        for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
            let (nx, ny) = (x + dx, y + dy);
            if nx < 0 || ny < 0 || nx as usize >= w || ny as usize >= h { continue; }
            if let Some((key, rgb)) = source[ny as usize * w + nx as usize] && key != 0 {
                for c in 0..3 { sum[c] += rgb[c] as f32; }
                n += 1.0;
            }
        }
        if n > 0.0 {
            let rgb = std::array::from_fn(|c| (sum[c] / n * SHADE).max(ink[c] as f32).round() as u8);
            *texel = Some((0, rgb));
        }
    }
}

/// Texel half-depths that swell with distance from the sprite's edge, so broad
/// shapes (gems, food, coils) read as rounded solids while one- and two-texel
/// strokes such as hafts keep the authored `edge` depth.
pub(super) fn pillow_depths(w: usize, h: usize, texels: &[Option<(u8, [u8; 3])>], edge: f32) -> Vec<f32> {
    const SWELL: f32 = 0.38;
    const STEPS: u8 = 2;
    // Manhattan distance to the nearest empty texel; outside the sheet is empty.
    let mut dist: Vec<u8> = texels.iter().map(|t| if t.is_some() { u8::MAX } else { 0 }).collect();
    for pass in 0..2 {
        let order: Box<dyn Iterator<Item = usize>> = if pass == 0 { Box::new(0..w * h) } else { Box::new((0..w * h).rev()) };
        for i in order {
            if dist[i] == 0 { continue; }
            let (x, y) = (i % w, i / w);
            let near = |dx: i32, dy: i32| {
                let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                if nx < 0 || ny < 0 || nx as usize >= w || ny as usize >= h { 0 } else { dist[ny as usize * w + nx as usize] }
            };
            let best = if pass == 0 { near(-1, 0).min(near(0, -1)) } else { near(1, 0).min(near(0, 1)) };
            dist[i] = dist[i].min(best.saturating_add(1));
        }
    }
    dist.iter().map(|&d| edge + SWELL * d.saturating_sub(1).min(STEPS) as f32).collect()
}
