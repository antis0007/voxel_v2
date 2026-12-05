//! Shared held and placed torch geometry in metres relative to the fuel crown.
use glam::{IVec3, Vec3};
use std::sync::LazyLock;

pub(crate) fn fuel_surface(pos: Vec3, wick: bool) -> [f32; 3] {
    let tag = if wick {
        -1.0 + pos.y * 5.0
    } else {
        -2.0 - (pos.y / 0.35).clamp(0.0, 1.0)
    };
    [pos.x / 0.08, pos.z / 0.08, tag]
}

/// Highest solid charcoal at a local crown coordinate; shared by fuel and flame meshing.
fn fuel_height(x:f32,z:f32) -> f32 {
    let x=(x/0.022+0.5).floor() as i32;
    let z=(z/0.022+0.5).floor() as i32;
    if x.abs()>2 || z.abs()>2 || x.abs()+z.abs()>3 {return f32::NEG_INFINITY;}
    let top=match (x,z) {(-1,0)|(0,1)|(1,-1)=>1,(0,0)=>2,_=>0};
    (top+1) as f32*0.011-0.014
}

// An uneven bed of charred fuel, not a rectangular emissive collar.
// Emit only exposed voxel faces so neighbouring chunks do not overlap.
pub(crate) fn wick() -> &'static Vec<[Vec3;4]> { &FUEL_CROWN }
static FUEL_CROWN: LazyLock<Vec<[Vec3;4]>> = LazyLock::new(|| {
    const CELL:f32=0.022;
    let occupied=|c:IVec3| {
        if c.x.abs()>2 || c.z.abs()>2 || c.x.abs()+c.z.abs()>3 {return false;}
        let top=match (c.x,c.z) {(-1,0)|(0,1)|(1,-1)=>1,(0,0)=>2,_=>0};
        c.y>=-1 && c.y<=top
    };
    let mut quads=Vec::new();
    for x in -2..=2 {for z in -2..=2 {for y in -1..=2 {
        let c=IVec3::new(x,y,z);
        if !occupied(c) {continue;}
        let lo=Vec3::new((x as f32-0.5)*CELL,y as f32*0.011-0.014,(z as f32-0.5)*CELL);
        let hi=lo+Vec3::new(CELL,0.011,CELL);
        for n in [IVec3::X,IVec3::NEG_X,IVec3::Y,IVec3::Z,IVec3::NEG_Z] {
            if !occupied(c+n) {quads.push(box_face(lo,hi,n));}
        }
    }}}
    quads
});

fn box_face(lo: Vec3, hi: Vec3, normal: IVec3) -> [Vec3; 4] {
    let axis = normal.abs();
    let u = IVec3::new(axis.z, axis.x, axis.y);
    let v = normal.cross(u);
    let n = normal.as_vec3();
    let u = u.as_vec3();
    let v = v.as_vec3();
    let center = (lo + hi) * 0.5;
    let half = (hi - lo) * 0.5;
    [n - u - v, n + u - v, n + u + v, n - u + v].map(|p| center + p * half)
}

pub(crate) static QUADS: LazyLock<Vec<[Vec3; 4]>> = LazyLock::new(|| {
    // Union connected tongues before emitting faces: no intersecting shells or
    // floating horizontal caps. Held and mounted torches use this same volume.
    const PIXEL: f32 = 0.012;
    let widths = [0.45_f32, 1.0, 0.80, 0.51, 0.30, 0.14, 0.0];
    let tongues = [
        (Vec3::ZERO, 0.23, 0.030, Vec3::new(0.012, 0.0, 0.008)),
        (Vec3::new(-0.026, 0.0, -0.020), 0.20, 0.027, Vec3::new(-0.014, 0.0, 0.012)),
        (Vec3::new(0.025, 0.0, 0.021), 0.18, 0.027, Vec3::new(0.015, 0.0, -0.010)),
        (Vec3::new(-0.022, 0.0, 0.026), 0.24, 0.024, Vec3::new(0.010, 0.0, 0.014)),
        (Vec3::new(0.024, 0.0, -0.024), 0.22, 0.024, Vec3::new(-0.012, 0.0, -0.012)),
        (Vec3::new(0.008, 0.15, 0.010), 0.105, 0.024, Vec3::new(0.012, 0.0, -0.005)),
    ];
    let origin = Vec3::new(-PIXEL * 0.5, -0.004, -PIXEL * 0.5);
    let occupied = |cell: IVec3| {
        let p = origin + (cell.as_vec3() + Vec3::splat(0.5)) * PIXEL;
        // Keep the entire flame voxel above every coal it spans, not just its centre.
        // Intersecting opaque shells produced sparkling slivers during flame motion.
        let mut solid=f32::NEG_INFINITY;
        for dx in [-0.499,0.0,0.499] { for dz in [-0.499,0.0,0.499] {
            solid=solid.max(fuel_height(p.x+dx*PIXEL,p.z+dz*PIXEL));
        }}
        if p.y-PIXEL*0.5 < solid+0.001 {return false;}
        tongues.iter().any(|&(offset, height, width, bend)| {
            let h = (p.y - origin.y - offset.y) / height;
            if !(0.0..1.0).contains(&h) {
                return false;
            }
            let row = h * (widths.len() - 1) as f32;
            let i = row as usize;
            let radius = width * (widths[i] + (widths[i + 1] - widths[i]) * row.fract());
            let delta = p - (offset + bend * h * h);
            let lateral = Vec3::new(delta.x, 0.0, delta.z);
            lateral.length() <= radius
        })
    };
    let mut out = Vec::new();
    for y in 0..27 {
        for z in -5..=5 {
            for x in -5..=5 {
                let cell = IVec3::new(x, y, z);
                if !occupied(cell) {
                    continue;
                }
                let lo = origin + cell.as_vec3() * PIXEL;
                let hi = lo + Vec3::splat(PIXEL);
                for normal in [
                    IVec3::X,
                    IVec3::NEG_X,
                    IVec3::Y,
                    IVec3::NEG_Y,
                    IVec3::Z,
                    IVec3::NEG_Z,
                ] {
                    if !occupied(cell + normal) {
                        out.push(box_face(lo, hi, normal));
                    }
                }
            }
        }
    }
    out
});

pub(crate) const SPARK_HALF: f32 = 0.006;
pub(crate) const SPARK_COLOR: [f32; 3] = [1.0, 0.85, 0.45];

pub(crate) fn spark_quad(kind: usize) -> [Vec3; 4] {
    [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(x, y)| {
        let across = [Vec3::X, Vec3::Z][kind];
        (across * x + Vec3::Y * y) * SPARK_HALF
    })
}

pub(crate) use super::torch_body::{body, clear_grip};
