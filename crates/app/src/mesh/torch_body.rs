//! Modular torch body and material tiers. See shaders/FIRE_STYLE.md.
use glam::Vec3;
use std::sync::LazyLock;

/// One authored body for both world and grip meshes. Heights use standing-torch metres.
pub(crate) struct BodyFace {
    pub corners: [Vec3; 4],
    pub color: [f32; 3],
    pub metal: bool,
}

const CORNER: f32 = 0.55;
const WRAP_START: f32 = 0.305;
const WRAP_PITCH: f32 = 0.029;
const WRAP_WIDTH: f32 = 0.027;
const WRAP_RADIUS: f32 = 0.037;
const WRAP_SLOPE: f32 = 0.009;
const WRAP_COUNT: usize = 7;

/// Correct a skinned hand point in standing-torch coordinates at the grip.
pub(crate) fn clear_grip(point: Vec3) -> Vec3 {
    if !(0.25..=0.56).contains(&point.y) { return point; }
    let radial = point.x.abs().max(point.z.abs())
        .max((point.x.abs() + point.z.abs()) / (1.0 + CORNER));
    // Use the wrap envelope across the thin seams so the curled fingers
    // follow one continuous surface. Ease into the exposed wood at each end.
    let y = point.y - point.x * WRAP_SLOPE / WRAP_RADIUS;
    let wrap_end = WRAP_START + (WRAP_COUNT - 1) as f32 * WRAP_PITCH + WRAP_WIDTH;
    let wrap = ((y - WRAP_START) / 0.012 + 1.0)
        .min((wrap_end - y) / 0.012 + 1.0).clamp(0.0, 1.0);
    let radius = 0.035 + (WRAP_RADIUS - 0.035) * wrap + 0.0045;
    if radial >= radius { return point; }
    if radial < 1e-6 { return point.with_x(radius); }
    let scale = radius / radial;
    Vec3::new(point.x * scale, point.y, point.z * scale)
}

/// Current world art is the default. The finer source treatment is retained for
/// a future coordinated art-resolution change, never selected by hardware quality.
#[derive(Clone,Copy)]
enum Detail { World, High }
fn selected_detail() -> Detail {
    match std::env::var("VOXEL_TORCH_DETAIL").as_deref() { Ok("high")=>Detail::High,_=>Detail::World }
}
static BODIES: LazyLock<[Vec<BodyFace>;3]> = LazyLock::new(|| std::array::from_fn(|tier|build_body(selected_detail(),tier as u8)));
pub(crate) fn body(tier:u8)-> &'static Vec<BodyFace> { &BODIES[usize::from(tier.min(2))] }
fn build_body(detail:Detail,tier:u8) -> Vec<BodyFace> {
    let high=matches!(detail,Detail::High);
    let mut faces = Vec::new();
    // Clipped square corners retain voxel character without the old block-stack silhouette.
    let ring = [(-1.0,-CORNER),(-CORNER,-1.0),(CORNER,-1.0),(1.0,-CORNER),
                (1.0,CORNER),(CORNER,1.0),(-CORNER,1.0),(-1.0,CORNER)];
    let mut section = |y0:f32,y1:f32,r0:f32,r1:f32,color:[f32;3],metal:bool, slope:f32| {
        let point = |i:usize,y:f32,r:f32| {
            let (x,z)=ring[i%8]; Vec3::new(x*r,y+x*slope,z*r)
        };
        for i in 0..8 {
            let shade = if i%2==0 {1.0} else {0.86};
            faces.push(BodyFace { corners:[point(i,y0,r0),point(i,y1,r1),point(i+1,y1,r1),point(i+1,y0,r0)],
                color:color.map(|c|c*shade),metal });
        }
        // A convex octagon is three proper quads; no zero-area triangles or centre seams.
        for (y,r,top) in [(y0,r0,false),(y1,r1,true)] {
            for ids in [[0,1,2,3],[0,3,4,5],[0,5,6,7]] {
                let mut corners=ids.map(|i|point(i,y,r));
                if top {corners.reverse();}
                faces.push(BodyFace {corners,color,metal});
            }
        }
    };
    // Warm exposed wood, narrower at the foot and waist, swelling toward the fuel.
    section(0.06,0.09,0.027,0.034,[0.34,0.21,0.11],false,0.0);
    section(0.09,0.30,0.034,0.031,[0.43,0.285,0.145],false,0.0);
    section(0.30,0.52,0.031,0.032,[0.38,0.24,0.12],false,0.0);
    section(0.52,0.65,0.032,0.039,[0.43,0.285,0.145],false,0.0);
    // Close-fitting diagonal wraps form a single readable grip, not spaced collars.
    for i in 0..WRAP_COUNT {
        let y=WRAP_START+i as f32*WRAP_PITCH;
        let c=if i%3==0 {[0.31,0.20,0.12]} else {[0.265,0.155,0.085]};
        section(y,y+WRAP_WIDTH,WRAP_RADIUS,WRAP_RADIUS,c,false,WRAP_SLOPE);
    }
    if tier==2 {
        // Reusable forged holder. Oxidised grey body and a limited worn rim.
        section(0.628,0.650,0.042,0.042,[0.34,0.38,0.40],true,0.0);
        section(0.650,0.725,0.039,0.058,[0.29,0.34,0.37],true,0.0);
        section(0.725,0.742,0.059,0.059,[0.42,0.44,0.43],true,0.0);
        section(0.742,0.775,0.048,0.042,[0.18,0.105,0.065],false,0.0);
    } else {
        // Bound combustible fibre/wood: the field recipes contain no iron.
        section(0.63,0.68,0.038,0.045,[0.39,0.27,0.14],false,0.0);
        let radius=if tier==0 {0.046}else{0.055};
        section(0.68,0.755,0.045,radius,[0.35,0.25,0.13],false,0.0);
        section(0.755,0.775,radius,0.042,[0.19,0.115,0.065],false,0.0);
        for y in [0.686,0.718] {
            section(y,y+0.012,radius+0.002,radius+0.002,[0.48,0.37,0.22],false,0.004);
        }
    }
    // Bake a small, shared pixel palette into the body faces. Long wood clusters,
    // leather wear and hammered iron use object-space coordinates on both render paths.
    let mut painted=Vec::new();
    for face in faces {
        let [a,b,c,d]=face.corners;
        let side=(b-a).y.abs()>0.01;
        let rows=if side {(((b-a).length()/if high {0.018}else{0.05}).ceil() as usize).clamp(1,8)} else {1};
        let cols=if side && high {3} else if side && face.metal {2} else {1};
        for y in 0..rows { for x in 0..cols {
            let at=|u:f32,v:f32| a.lerp(d,u).lerp(b.lerp(c,u),v);
            let u=x as f32/cols as f32; let v=y as f32/rows as f32;
            let du=1.0/cols as f32; let dv=1.0/rows as f32;
            let mid=at(u+du*0.5,v+dv*0.5);
            let leather=mid.y>0.29 && mid.y<0.53;
            let hash=|p:Vec3| ((p.dot(Vec3::new(127.1,311.7,74.7))).sin()*43758.547).fract().abs();
            let density=if high {Vec3::new(240.0,if leather || face.metal {100.0}else{24.0},240.0)}else{Vec3::splat(20.0)};
            let q=(mid*density).floor();
            let h=hash(q);
            let tone=if !high {if h<0.2 {0.90}else if h>0.80 {if face.metal {1.20}else{1.08}}else{1.0}} else if face.metal {if h<0.2 {0.80}else if h>0.75 {1.23}else{1.0}}
                else if leather {if h<0.2 {0.82}else if h>0.76 {1.18}else{1.0}}
                else {if h<0.25 {0.76}else if h>0.74 {1.16}else{1.0}};
            let lift=if face.metal {1.32}else if leather {1.12}else{1.12};
            painted.push(BodyFace {corners:[at(u,v),at(u,v+dv),at(u+du,v+dv),at(u+du,v)],
                color:face.color.map(|c|(c*tone*lift).min(1.0)),metal:face.metal});
        }}
    }
    painted
}
