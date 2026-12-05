//! Local, depth-tested scenery for streamed water. The deterministic anchors
//! let schools and bed clusters occupy the same place during a swim or dive.

use super::Model;
use crate::render::ChunkCache;
use crate::world::{BlockId as B, World, chunk_coord_from_world_block};
use engine_worldgen::hash3;
use glam::{IVec3, Quat, Vec3};
mod bed;
mod school;

const SCHOOL_CELL: f32 = 7.0;

fn block(chunks: &ChunkCache, cell: IVec3) -> Option<B> {
    Some(
        chunks
            .cpu_chunks
            .get(&chunk_coord_from_world_block(cell))?
            .get_world(cell),
    )
}

fn wet(chunks: &ChunkCache, p: Vec3, scale: f32) -> bool {
    let voxel = p / scale;
    let cell = voxel.floor().as_ivec3();
    chunks
        .cpu_chunks
        .get(&chunk_coord_from_world_block(cell))
        .is_some_and(|chunk| {
            chunk.get_world(cell) == B::Water && voxel.y - (cell.y as f32) < chunk.meta_without_blocks().water_fill(cell)
        })
}

pub(super) fn draw(mesh: &mut Model, world: &World, eye: Vec3, chunks: &ChunkCache) {
    let scale = world.voxel_scale.meters();
    if !wet(chunks, eye, scale) {
        return;
    }
    let seed = world.seed ^ 0x7a6e_2851;
    let time = world.adventure.time;
    let sea = (world.sample_config().water_level() + 1) as f32 * scale;
    draw_schools(mesh, chunks, eye, scale, seed, time, eye.y < sea + 0.2);
    bed::draw(mesh, chunks, eye, scale, seed, time, sea);
}

fn draw_schools(
    mesh: &mut Model,
    chunks: &ChunkCache,
    eye: Vec3,
    scale: f32,
    seed: u32,
    time: f32,
    marine: bool,
) {
    let home = (eye / SCHOOL_CELL).floor().as_ivec3();
    school::begin(seed,time,home,eye);
    for y in -1..=1 {
        for z in -1..=1 {
            for x in -1..=1 {
                let cell = home + IVec3::new(x, y, z);
                let key = hash3(cell.x, cell.y, cell.z, seed);
                if key < 0.37 {
                    continue;
                }
                let pick = |salt| hash3(cell.x, cell.y, cell.z, seed ^ salt) - 0.5;
                let anchor = (cell.as_vec3() + Vec3::splat(0.5)) * SCHOOL_CELL
                    + Vec3::new(pick(19), pick(41), pick(73)) * 3.2;
                if anchor.distance_squared(eye) > 15.0 * 15.0 || !wet(chunks, anchor, scale) {
                    continue;
                }
                let (body, fins) = if marine && key > 0.73 {
                    ([0.19, 0.59, 0.68], [0.90, 0.61, 0.25])
                } else if marine {
                    ([0.46, 0.67, 0.73], [0.28, 0.45, 0.54])
                } else {
                    ([0.64, 0.69, 0.55], [0.50, 0.42, 0.23])
                };
                let count=3+(key*3.0) as usize;
                let school=school::sample(cell,anchor,key,time,count,|p| wet(chunks,p,scale));
                for (i,pose) in school.iter().enumerate().take(count) {
                    let forward=pose.velocity.try_normalize().unwrap_or(Vec3::Z);
                    let lateral=forward.cross(Vec3::Y).try_normalize().unwrap_or(Vec3::X);
                    let bank = Quat::from_axis_angle(forward, pose.bank);
                    let side = bank * lateral;
                    let p = pose.pos;
                    let len = 0.32 + 0.36 * key + (i % 3) as f32 * 0.055;
                    if p.distance_squared(eye) < 0.9
                        || !wet(chunks, p, scale)
                        || !wet(chunks, p + forward * len * 0.6, scale)
                        || !wet(chunks, p - forward * len * 0.7, scale)
                    {
                        continue;
                    }
                    fish(
                        mesh,
                        p,
                        forward,
                        side,
                        len,
                        pose.phase,
                        body,
                        fins,
                        if marine && key > 0.73 {1.0} else {0.68},
                        p.distance_squared(eye) < 49.0,
                    );
                }
            }
        }
    }
}

fn fish(
    mesh: &mut Model,
    p: Vec3,
    forward: Vec3,
    side: Vec3,
    len: f32,
    kick: f32,
    body: [f32; 3],
    fins: [f32; 3],
    depth: f32,
    detailed: bool,
) {
    let start=mesh.vertices.len();
    let up = side.cross(forward).normalize();
    // Body flex grows toward the tail. Shared ring vertices keep the skin
    // joined while the head stays stable; no bone actors or heap allocations.
    let point = |x:f32,y:f32,z:f32| {
        let rear = ((0.35-z)/0.85).clamp(0.0,1.0);
        p + (side*(x + (kick - rear*1.7).sin()*0.10*rear*rear)
            + up*y*depth + forward*z)*len
    };
    let top_colour = body.map(|c| c * 0.72);
    let belly_colour = body.map(|c| (c * 1.18 + 0.09).min(1.0));
    let rings = [(0.43,0.035,0.055),(0.19,0.13,0.18),(-0.12,0.10,0.14),(-0.36,0.025,0.035)]
        .map(|(z,w,h)| {
            let centre=point(0.0,0.0,z);
            [centre+side*w*len,centre+up*h*depth*len,centre-side*w*len,centre-up*h*0.85*depth*len]
        });
    let mut face = |a:Vec3,b:Vec3,c:Vec3,outward:Vec3,colour:[f32;3]| {
        let n=(b-a).cross(c-a).normalize_or_zero();
        if n.dot(outward)<0.0 {mesh.triangle([a,c,b],-n,colour,0.0);}
        else {mesh.triangle([a,b,c],n,colour,0.0);}
    };
    // Distant fish retain the body and forked tail, without tiny eye/fin work.
    let sections=if detailed {&[(0,1),(1,2),(2,3)][..]} else {&[(1,3)][..]};
    for &(r,end) in sections {for k in 0..4 {
        let next=(k+1)%4;
        let normal=if k<2 {up} else {-up};
        let color=if k<2 {top_colour} else {belly_colour};
        face(rings[r][k],rings[end][k],rings[end][next],normal,color);
        face(rings[r][k],rings[end][next],rings[r][next],normal,color);
    }}
    for k in 0..4 {
        let front=if detailed {0} else {1};
        face(point(0.0,0.0,0.53),rings[front][k],rings[front][(k+1)%4],forward,body);
        face(point(0.0,0.0,-0.40),rings[3][k],rings[3][(k+1)%4],-forward,body);
    }
    // Forked caudal fin. Both faces have opposite winding, not only normals.
    for sign in [-1.0,1.0] {for vertical in [-1.0,1.0] {
        face(point(0.0,0.0,-0.36),point(0.0,vertical*0.20,-0.70),
            point(0.0,0.0,-0.58),side*sign,fins);
    }}
    if detailed {
        for sign in [-1.0,1.0] {
            face(point(0.0,0.16,0.15),point(0.0,0.29,-0.05),point(0.0,0.12,-0.20),side*sign,fins);
            let root=point(sign*0.105,-0.015,0.15);
            let tip=point(sign*(0.23+(kick*0.5).sin()*0.025),-0.06,-0.08);
            let end=point(sign*0.09,-0.03,-0.06);
            face(root,tip,end,up,fins); face(root,tip,end,-up,fins);
            let eye=point(sign*0.079,0.025,0.32);
            let a=eye+up*len*0.018; let b=eye+forward*len*0.021;
            let c=eye-up*len*0.018; let d=eye-forward*len*0.021;
            face(a,b,c,side*sign,[0.04,0.055,0.065]);
            face(a,c,d,side*sign,[0.04,0.055,0.065]);
        }
    }
    let scale=mesh.scale_meters();
    for vertex in &mut mesh.vertices[start..] {
        let local=Vec3::from_array(vertex.pos)*scale-p;
        vertex.surface=[local.dot(forward),local.dot(up),super::AUTHORED_SURFACE,70.0];
    }
}

/// Native geometry and motion samples for an offline art review, not gameplay.
pub(crate) fn export_art(folder:&std::path::Path)->anyhow::Result<()> {
    std::fs::create_dir_all(folder)?;
    let mut frames=Vec::new();
    for (species,depth) in [("slender",0.68),("deep-bodied",1.0)] {
        for detailed in [false,true] {for frame in 0..32 {
            let mut mesh=Model::with_vertices(1.0,Vec::with_capacity(150));
            fish(&mut mesh,Vec3::ZERO,Vec3::Z,Vec3::X,1.0,frame as f32*std::f32::consts::TAU/32.0,
                [0.46,0.67,0.73],[0.28,0.45,0.54],depth,detailed);
            let vertices:Vec<_>=mesh.vertices.iter().map(|v|serde_json::json!([v.pos,v.normal,v.color])).collect();
            let file=format!("{species}-{}-{frame:02}.json",if detailed {"near"} else {"far"});
            std::fs::write(folder.join(&file),serde_json::to_vec(&vertices)?)?;
            frames.push(serde_json::json!({"species":species,"detailed":detailed,"frame":frame,"file":file,"triangles":vertices.len()/3}));
        }}
    }
    std::fs::write(folder.join("index.json"),serde_json::to_vec_pretty(&serde_json::json!({
        "source":include_str!("aquatic.rs"),"schoolSource":include_str!("aquatic/school.rs"),"frames":frames,
        "scope":"Native fish rig cycle; not renderer, flocking or gameplay evidence"
    }))?)?;
    Ok(())
}
