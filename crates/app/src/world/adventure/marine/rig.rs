//! Fixed-budget faceted squid: shared loft rings, no hidden segment caps.
//! Eight curled arms and two feeding clubs; no per-limb physics or allocation.
use super::{Profile, State};
use crate::mesh::{Vertex3, models::{Model, AUTHORED_SURFACE}};
use glam::{Quat, Vec3};

struct Skin<'a> { mesh: &'a mut Model, center: Vec3, rotation: Quat, size: f32 }
impl Skin<'_> {
    fn triangle(&mut self, mut p: [Vec3; 3], outward: Vec3, color: [f32; 3]) {
        let mut normal=(p[1]-p[0]).cross(p[2]-p[0]).normalize_or_zero();
        if normal.length_squared()<0.5 { return; }
        if normal.dot(outward)<0.0 { p.swap(1,2); normal=-normal; }
        for point in p {
            let metric=point*self.size;
            let n=normal.abs();
            let uv=if n.y>=n.x && n.y>=n.z {[metric.x,metric.z]}
                else if n.x>=n.z {[metric.z,metric.y]} else {[metric.x,metric.y]};
            self.mesh.vertices.push(Vertex3 {
                pos:((self.center+self.rotation*metric)/self.mesh.scale_meters()).to_array(),
                normal:(self.rotation*normal).to_array(),color,
                surface:[uv[0],uv[1],AUTHORED_SURFACE,70.0],ao_strength:1.0,
            });
        }
    }
    fn quad(&mut self,p:[Vec3;4],outward:Vec3,color:[f32;3]) {
        self.triangle([p[0],p[1],p[2]],outward,color);
        self.triangle([p[0],p[2],p[3]],outward,color);
    }
    fn plate(&mut self,c:Vec3,size:Vec3,color:[f32;3]) {
        self.mesh.material_box(self.center+self.rotation*c*self.size,size*self.size,self.rotation,color,70.0,0.0);
    }
}
fn tint(a:[f32;3],b:[f32;3],t:f32)->[f32;3] { std::array::from_fn(|i|a[i]*(1.0-t)+b[i]*t) }

pub(super) fn draw(m:&mut Model,center:Vec3,rotation:Quat,p:&Profile,s:&State,flash:bool) {
    let mut skin=Skin{mesh:m,center,rotation,size:p.length};
    let fold=s.fin_fold;
    let prepare=s.threat;
    // Larger animals undulate more slowly; action transitions are blended.
    let tempo=(3.6/p.length).sqrt().clamp(0.55,1.4);
    let clock=s.clock*tempo;
    let inflate=1.0+s.contraction+(clock*2.2).sin()*0.018*(1.0-fold);
    let base=if flash {[0.95,0.82,0.64]} else {p.color};
    // Chromatophores: camo blends toward a seabed tone, pattern pulses a warning.
    let base=if s.camo>0.0 || s.pattern>0.0 {
        tint(tint(base,[0.36,0.34,0.30],s.camo*0.6),[0.85,0.30,0.15],s.pattern*0.4)
    } else {base};
    let pale=tint(base,[0.48,0.39,0.36],0.32);
    let dark=tint(base,[0.11,0.08,0.12],0.42);
    let display=tint(base,[0.78,0.36,0.19],prepare*0.32);
    // Beveled, eight-sided mantle: full shoulder, long point, connected surface.
    let rings=[(-0.025,0.084),(0.015,0.105),(0.075,0.108),(0.14,0.100),
        (0.205,0.084),(0.265,0.063),(0.315,0.038),(0.355,0.010)];
    let rp=|r:usize,k:usize| {
        let a=(k as f32+0.5)*std::f32::consts::TAU/8.0;
        Vec3::new(a.cos()*rings[r].1*inflate,a.sin()*rings[r].1*0.84*inflate,rings[r].0)
    };
    for r in 0..7 { for side in 0..8 {
        let next=(side+1)%8;
        let points=[rp(r,side),rp(r+1,side),rp(r+1,next),rp(r,next)];
        let outward=(points[0]+points[3])*0.5-Vec3::Z*rings[r].0;
        let color=if outward.y < -0.025 {pale} else if outward.y>0.025 {dark} else {display};
        skin.quad(points,outward,color);
    }}
    for side in 0..8 {
        skin.triangle([Vec3::new(0.0,0.0,-0.025),rp(0,side),rp(0,(side+1)%8)],Vec3::NEG_Z,pale);
        skin.triangle([Vec3::new(0.0,0.0,0.365),rp(7,side),rp(7,(side+1)%8)],Vec3::Z,display);
    }
    // Quiet skin: countershading is enough. No studs, scales, ornamental spots
    // or high-frequency detail that would turn the animal into a toy/armored foe.
    // Diamond fins with a travelling bend, folded closer during jetting.
    for side in [-1.0f32,1.0] {
        let beat=(clock*2.4+side*0.4).sin()*0.022*(1.0-fold);
        let outline = [
            Vec3::new(side * 0.058, 0.0, 0.125),
            Vec3::new(side * (0.209 - fold * 0.084), beat - fold * 0.043, 0.231),
            Vec3::new(side * 0.018, 0.0, 0.351),
            Vec3::new(side * 0.022, 0.0, 0.231),
        ];
        let ridge = Vec3::new(side * (0.115 - fold * 0.043), beat * 0.44 - fold * 0.018, 0.235);
        for edge in 0..outline.len() {
            let a = outline[edge];
            let b = outline[(edge + 1) % outline.len()];
            skin.triangle([a, b, ridge + Vec3::Y * 0.007], Vec3::Y, display);
            skin.triangle([a, b, ridge - Vec3::Y * 0.004], Vec3::NEG_Y, pale);
        }
    }
    // Narrow head joined to the mantle: no boxy face or human-like expression.
    let head=[(-0.122,0.048),(-0.072,0.071),(-0.025,0.080)];
    let hp=|r:usize,k:usize| {
        let angle=(k as f32+0.5)*std::f32::consts::TAU/8.0;
        Vec3::new(angle.cos()*head[r].1,angle.sin()*head[r].1*0.78,head[r].0)
    };
    for ring in 0..2 { for face in 0..8 {
        let next=(face+1)%8;
        let outward=(hp(ring,face)+hp(ring,next))*0.5-Vec3::Z*head[ring].0;
        skin.quad([hp(ring,face),hp(ring+1,face),hp(ring+1,next),hp(ring,next)],outward,
            if outward.y<0.0 {pale} else {display});
    }}
    skin.plate(Vec3::new(0.0,-0.067,-0.026),Vec3::new(0.034,0.028,0.065),pale); // siphon
    skin.plate(Vec3::new(0.0,-0.071,-0.060),Vec3::new(0.024,0.016,0.006),dark);
    // Real lateral eyes, nearly black and faceted, without white rims, eyebrows,
    // bright cartoon catchlights or an expressive front-facing pair.
    for side in [-1.0f32,1.0] {
        let eye = |k: usize, inner: bool| {
            let angle = (k as f32 + 0.5) * std::f32::consts::TAU / 8.0;
            let radius = if inner { 0.017 } else { 0.024 };
            let depth = if inner { 0.066 } else { 0.046 };
            Vec3::new(side * depth, angle.sin() * radius, -0.068 + angle.cos() * radius * 1.20)
        };
        let ink = [0.012, 0.014, 0.018];
        for face in 0..8 {
            let next = (face + 1) % 8;
            skin.quad([eye(face, false), eye(face, true), eye(next, true), eye(next, false)], Vec3::X * side, ink);
            skin.triangle([Vec3::new(side * 0.071, 0.0, -0.068), eye(face, true), eye(next, true)], Vec3::X * side, ink);
        }
    }
    for face in 0..8 {
        skin.triangle(
            [Vec3::new(0.0, 0.0, head[0].0), hp(0, face), hp(0, (face + 1) % 8)],
            Vec3::NEG_Z,
            dark,
        );
    }
    for arm in 0..10 {
        let feeding=arm>=8;
        let angle=if feeding {if arm==8 {std::f32::consts::PI*1.25} else {std::f32::consts::PI*1.75}}
            else {(arm as f32+0.5)*std::f32::consts::TAU/8.0};
        let radial=Vec3::new(angle.cos(),angle.sin(),0.0);
        let across=Vec3::new(-angle.sin(),angle.cos(),0.0);
        let extension = s.extension;
        let reach = if feeding { 0.29 + extension * 0.32 } else { 0.22 + (arm % 3) as f32 * 0.018 };
        let segments = if feeding { 7 } else { 5 };
        let spread = if feeding {
            0.044 - extension * 0.026
        } else {
            // The crown opens during the tell and capture, and trails close in the jet.
            0.024 + (1.0 - fold) * (0.028 + prepare * 0.042 + extension * 0.062)
        };
        let point = |t: f32| {
            let curl = if feeding { 0.012 } else { 0.036 };
            let sweep = spread * t * (1.0 - t * 0.20) - curl * t * t * t * (1.0 - fold);
            let loose = (1.0 - fold * 0.88) * (1.0 - extension * 0.84);
            let sway = (clock * 2.1 + angle - t * 5.0).sin() * 0.017 * t * t * loose;
            radial * (0.039 + sweep) + across * sway + Vec3::NEG_Z * (0.116 + reach * t)
        };
        let mut joints=[Vec3::ZERO;8];
        debug_assert!(segments + 1 <= joints.len());
        let segments = segments.clamp(1, joints.len() - 1);
        let count = segments + 1;
        for (index,joint) in joints[..count].iter_mut().enumerate() {
            *joint=point(index as f32/segments as f32);
        }
        let ring = |index: usize, face: usize| {
            let theta = face as f32 * std::f32::consts::TAU / 6.0;
            let (depth, width) = if feeding {
                // The distal rings widen and flatten into the feeding club.
                const CLUB: [(f32, f32); 8] = [
                    (0.009, 0.009), (0.008, 0.008), (0.007, 0.007), (0.006, 0.006),
                    (0.005, 0.005), (0.007, 0.013), (0.009, 0.018), (0.002, 0.004),
                ];
                CLUB[index]
            } else {
                let radius = 0.015 - 0.013 * (index as f32 / segments as f32);
                (radius, radius)
            };
            radial * (theta.cos() * depth) + across * (theta.sin() * width)
        };
        for segment in 0..segments {
            let a = joints[segment];
            let b = joints[segment + 1];
            for face in 0..6 {
                let next = (face + 1) % 6;
                let first = ring(segment, face);
                let last = ring(segment, next);
                let outward = first + last;
                // The inward face suggests the suction surface with one color band.
                let color = if outward.dot(radial) < 0.0 { pale } else { display };
                skin.quad(
                    [a + first, b + ring(segment + 1, face), b + ring(segment + 1, next), a + last],
                    outward,
                    color,
                );
            }
        }
        let end = joints[segments];
        for face in 0..6 {
            skin.triangle(
                [end, end + ring(segments, face), end + ring(segments, (face + 1) % 6)],
                Vec3::NEG_Z,
                display,
            );
        }
    }
}

