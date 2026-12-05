//! Sealed aerial infrastructure, authored in metres. Sparse seed placement and
//! calendar-driven mechanisms are independent of terrain/entity residency.
use super::{Model, Quat, Vec3, architecture::{part,strut}};
use crate::world::{World,DayNightCycle,orbital::megastructures::{self as catalog,Kind}};

use super::palette::{CERAMIC as SHELL,STEEL as METAL,GRAPHITE as DARK,COPPER};

/// Geometry detail tier for an orbiting megastructure.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Detail { Full, Silhouette,
    /// Hull with the moving parts kept; fine trusses, panels and lights skipped.
    Medium }

pub const FAR_TIER_ENTER:f32=12.0;
pub const FAR_TIER_EXIT:f32=10.0;

/// Select detail tier from slant distance and structure span with 12/10 hysteresis.
pub fn detail_for(slant_m:f32,span_m:f32,prev:Detail)->Detail {
    if span_m<=0.0 || !slant_m.is_finite() || !span_m.is_finite() {
        return Detail::Full;
    }
    let ratio=slant_m/span_m;
    match prev {
        Detail::Full|Detail::Medium=>if ratio>FAR_TIER_ENTER {Detail::Silhouette} else {Detail::Full},
        Detail::Silhouette=>if ratio<FAR_TIER_EXIT {Detail::Full} else {Detail::Silhouette},
    }
}

pub(super) fn long_range_since(mesh:&mut Model,mark:usize) {
    for v in &mut mesh.vertices[mark..] {
        if v.surface[2]==62.0 {v.surface[2]=63.0;}
        else {v.surface[1]=3.0;}
    }
}
pub(super) fn build(mesh:&mut Model,world:&World,day:&DayNightCycle,viewer:Vec3)->usize {
    let use_far_tier=catalog::far_tier_switch();
    let use_lod=catalog::lod_switch();
    let (built,verts,tiers)=emit(mesh,world,day,world.orbital.planet_tick,viewer,|c| {
        if use_lod {
            catalog::lod_level(c.distance_m as f64)
        } else if use_far_tier {
            let prev=if catalog::prev_far_tier(c.site.kind) {Detail::Silhouette} else {Detail::Full};
            let span_m=c.site.kind.span_m();
            let next=detail_for(c.distance_m,span_m,prev);
            let was_sil=catalog::set_prev_far_tier(c.site.kind,next==Detail::Silhouette);
            if (next==Detail::Silhouette)!=was_sil {
                eprintln!("[megastructure] tier {:?} {:?}->{:?} slant={:.0}m span={:.0}m",
                    c.site.kind,prev,next,c.distance_m,span_m);
            }
            match next {
                Detail::Full=>catalog::DetailLevel::Full,
                Detail::Silhouette=>catalog::DetailLevel::Hull,
                Detail::Medium=>catalog::DetailLevel::Medium,
            }
        } else {
            catalog::contact_detail(c)
        }
    });
    catalog::record_vertices(verts);
    catalog::record_rebuilds(built);
    catalog::record_lod(tiers);
    verts
}

/// Geometry of one rigid piece, built once around its own origin in metres.
/// Every input the vertices depend on is part of the variant.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Asset {
    Hull(Kind),
    /// Foundry arches, bays and pylons; everything but the gantry.
    FoundryFrame,
    Gantry,
    /// Habitat docking spine, drum mounts and heat rejection banks.
    HabitatSpine,
    /// One habitat drum; `lamps` is the site key's lit-window phase (key % 3).
    Drum { lamps:u32 },
    /// Mirror hub, receiver, spokes and stubs; `snapped` is key % 7.
    MirrorRing { snapped:u32 },
    Petal,
    /// The whole tumbling relay, shaped by its site key.
    Relay { key:u32 },
}
impl Asset {
    fn id(self,scale:f32)->u64 {
        let (tag,variant)=match self {
            Asset::Hull(kind)=>(0,kind as u32),
            Asset::FoundryFrame=>(1,0),
            Asset::Gantry=>(2,0),
            Asset::HabitatSpine=>(3,0),
            Asset::Drum{lamps}=>(4,lamps),
            Asset::MirrorRing{snapped}=>(5,snapped),
            Asset::Petal=>(6,0),
            Asset::Relay{key}=>(7,key),
        };
        super::super::posed::key(&[0x4d45_4741,tag,variant,scale.to_bits()])
    }
    fn build(self,mesh:&mut Model) {
        match self {
            Asset::Hull(kind)=>hull(mesh,kind),
            Asset::FoundryFrame=>foundry_frame(mesh),
            Asset::Gantry=>part(mesh,Vec3::ZERO,Vec3::new(180.0,70.0,650.0),Quat::IDENTITY,[0.55,0.36,0.15],0.5),
            Asset::HabitatSpine=>habitat_spine(mesh),
            Asset::Drum{lamps}=>habitat_drum(mesh,lamps),
            Asset::MirrorRing{snapped}=>mirror_ring(mesh,snapped),
            Asset::Petal=>mirror_petal(mesh),
            Asset::Relay{key}=>dead_relay(mesh,key),
        }
    }
    /// Structure-local vertices with the kind's scale and the per-structure
    /// surface passes applied, ready to pose. Built once per asset and scale.
    fn bake(self,scale:f32)->Vec<crate::mesh::Vertex3> {
        let mut local=Model::with_vertices(1.0,Vec::new());
        self.build(&mut local);
        local.scale_since(0,Vec3::ZERO,Vec3::splat(scale));
        long_range_since(&mut local,0);
        for vertex in &mut local.vertices {
            if vertex.surface[2]==63.0 {
                vertex.surface[0]*=scale;
                vertex.surface[1]*=scale;
            }
        }
        local.vertices
    }
}

/// One rigid piece posed in its structure's frame (metres, before the kind's scale).
#[derive(Clone,Copy,Debug)]
struct Piece { asset:Asset, rotation:Quat, at:Vec3 }

/// The rigid pieces of one structure at this clock. Mechanisms move whole
/// pieces, so an asset's vertices never change after their first build; only
/// these few transforms are recomputed per frame.
fn pieces(kind:Kind,detail:Detail,day:&DayNightCycle,key:u32,sun:Vec3,out:&mut Vec<Piece>) {
    let fixed=|asset| Piece{asset,rotation:Quat::IDENTITY,at:Vec3::ZERO};
    if detail==Detail::Silhouette {
        out.push(fixed(Asset::Hull(kind)));
        return;
    }
    if detail==Detail::Medium {
        // Full pieces with each fine frame swapped for the hull in the same
        // pose; the hull already carries the drums, so separate drums drop.
        let mut full=Vec::new();
        pieces(kind,Detail::Full,day,key,sun,&mut full);
        full.retain(|p|!matches!(p.asset,Asset::Drum{..}));
        for p in &mut full {
            if matches!(p.asset,Asset::FoundryFrame|Asset::HabitatSpine|Asset::MirrorRing{..}|Asset::Relay{..}) {p.asset=Asset::Hull(kind);}
        }
        out.extend(full);
        return;
    }
    match kind {
        Kind::Foundry=>{
            out.push(fixed(Asset::FoundryFrame));
            // One slow maintenance gantry, continuously wrapping along a closed rail.
            // Sinusoidal travel eases at the ends; no pulsing beams or camera effects.
            let phase=(catalog::seconds(day)*std::f64::consts::TAU/30_000.0).rem_euclid(std::f64::consts::TAU) as f32+(key&255) as f32*0.02;
            out.push(Piece{asset:Asset::Gantry,rotation:Quat::IDENTITY,at:Vec3::new(phase.sin()*2700.0,90.0,0.0)});
        }
        Kind::TwinHabitat=>{
            out.push(fixed(Asset::HabitatSpine));
            // Counter-rotate the drums around their stationary docking spine.
            let spin=catalog::rotation_angle(day,2.0);
            for side in [-1.0,1.0] {
                out.push(Piece{asset:Asset::Drum{lamps:key%3},rotation:Quat::from_rotation_x(side*spin),at:Vec3::Z*side*620.0});
            }
        }
        Kind::MirrorArray=>mirror_pieces(day,key,sun,out),
        Kind::DeadRelay=>{
            // Slow tumble about an axis fixed by the site key.
            let axis=Vec3::new(0.35+unit(key,1),0.2+unit(key,2),0.6+unit(key,3)).normalize();
            let angle=(catalog::seconds(day)*std::f64::consts::TAU/40_000.0).rem_euclid(std::f64::consts::TAU) as f32;
            out.push(Piece{asset:Asset::Relay{key},rotation:Quat::from_axis_angle(axis,angle),at:Vec3::ZERO});
        }
    }
}

/// Builds one structure into `mesh` on the CPU, posing each piece about
/// `origin` (metres). Matches the placed path before the site transform.
#[cfg(test)]
fn build_structure(mesh:&mut Model,kind:Kind,day:&DayNightCycle,key:u32,sun:Vec3,detail:Detail,origin:Vec3)->usize {
    let start=mesh.mark();
    let mut list=Vec::new();
    pieces(kind,detail,day,key,sun,&mut list);
    for piece in list {
        let mark=mesh.mark();
        piece.asset.build(mesh);
        mesh.rotate_since(mark,Vec3::ZERO,piece.rotation);
        let shift=(origin+piece.at)/mesh.scale;
        for vertex in &mut mesh.vertices[mark..] {
            vertex.pos=(Vec3::from_array(vertex.pos)+shift).to_array();
        }
    }
    mesh.mark()-start
}
/// Megastructure vertex counts (full geometry, far switch applied as if on) for
/// the current orbit state, counted without a rendered frame so headless runs
/// can read the drop. Leaves the per-frame readout untouched.
pub(crate) fn vertex_counts(world:&World,day:&DayNightCycle,viewer:Vec3)->(usize,usize) {
    let mut full=Model::with_vertices(1.0,Vec::new());
    let tick=crate::planet::tick_of(day);
    let (_,full_verts,_)=emit(&mut full,world,day,tick,viewer,|_|catalog::DetailLevel::Full);
    let mut far=Model::with_vertices(1.0,Vec::new());
    let (_,far_verts,_)=emit(&mut far,world,day,tick,viewer,|c|catalog::detail_level(c.distance_m as f64,c.site.kind.length_m()));
    (full_verts,far_verts)
}
/// Vertices of one structure of each kind (catalogue order) at the full,
/// medium and coarse tiers, built on the CPU without a frame for headless
/// probes. Non-indexed, so these are also the index counts.
pub(crate) fn lod_tier_vertex_counts(day:&DayNightCycle)->[(Kind,[usize;3]);4] {
    [Kind::Foundry,Kind::TwinHabitat,Kind::MirrorArray,Kind::DeadRelay].map(|kind| {
        let counts=[Detail::Full,Detail::Medium,Detail::Silhouette].map(|detail| {
            let mut list=Vec::new();
            pieces(kind,detail,day,7,Vec3::Y,&mut list);
            list.iter().map(|piece| {
                let mut scratch=Model::with_vertices(1.0,Vec::new());
                piece.asset.build(&mut scratch);
                scratch.mark()
            }).sum()
        });
        (kind,counts)
    })
}
/// Places every visible structure's pieces from the resident asset pool
/// (`posed`). While a renderer records the frame the GPU poses them, so a
/// structure costs a few transforms instead of a per-frame CPU rebuild of its
/// vertices. Returns (assets built by this call, vertices placed). `day` is
/// the orbit display clock (flat-world orbits, mechanism phase); `rails_tick`
/// places the structures on planet worlds, where they orbit the real body.
fn emit(mesh:&mut Model,world:&World,day:&DayNightCycle,rails_tick:u64,viewer:Vec3,detail:impl Fn(&catalog::Contact)->catalog::DetailLevel)->(usize,usize,[(usize,usize);3]) {
    use super::super::posed;
    let (mut built,mut verts)=(0,0);
    let mut tiers=[(0usize,0usize);3];
    let planet=world.world_type==crate::world::WorldType::Planet;
    let on_planet=if planet {catalog::planet_contacts_at(world.seed,rails_tick,viewer)} else {None};
    let mut list=Vec::new();
    // Below-limb structures are already dropped by `contacts`.
    for c in on_planet.unwrap_or_else(||catalog::contacts(false,world.seed,day,viewer)) {
        let level=detail(&c);
        let slot=catalog::lod_slot(level);
        let tier=match level {
            catalog::DetailLevel::Hull=>Detail::Silhouette,
            catalog::DetailLevel::Full=>Detail::Full,
            catalog::DetailLevel::Medium=>Detail::Medium,
        };
        let before=verts;
        let sun=if c.site.kind==Kind::MirrorArray {
            c.site.orientation.inverse()*catalog::planet_sun_local(rails_tick,viewer).filter(|_|planet).unwrap_or_else(||super::observer_sun(day,viewer))
        } else {
            Vec3::Y
        };
        let scale=c.site.kind.scale();
        list.clear();
        pieces(c.site.kind,tier,day,c.site.key,sun,&mut list);
        for piece in &list {
            let range=posed::intern(piece.asset.id(scale),|| {built+=1;piece.asset.bake(scale)});
            verts+=range.1 as usize;
            // Author UVs and small fittings near the local origin; the site
            // translation is added last, in the pose. Positive AO tag is
            // private to celestial meshes; the fragment path reads eclipse.
            posed::place_shaded(mesh,range,c.site.orientation*piece.rotation,
                c.site.position+c.site.orientation*(piece.at*scale),4.0+c.site.sunlight);
        }
        if let Some(t)=tiers.get_mut(slot) {t.0+=1;t.1+=verts-before;}
    }
    (built,verts,tiers)
}
/// Far silhouette: only the main body primitives of each structure, with no
/// trusses, panels or lights. Reached only with "Megastructure far detail" on.
fn hull(mesh:&mut Model,kind:Kind) {
    let p=Vec3::ZERO;
    match kind {
        Kind::Foundry=>for z in [-240.0,240.0] {
            strut(mesh,p+Vec3::new(-3200.0,0.0,z),p+Vec3::new(3200.0,0.0,z),24.0,METAL);
            let node=|i:usize| {let u=i as f32/8.0;p+Vec3::new(-3200.0+6400.0*u,(u*std::f32::consts::PI).sin()*1800.0,z)};
            for i in 0..8 {strut(mesh,node(i),node(i+1),26.0,SHELL);}
        },
        Kind::TwinHabitat=>{
            part(mesh,p,Vec3::new(4100.0,90.0,100.0),Quat::IDENTITY,METAL,0.5);
            for side in [-1.0,1.0] {
                super::pressure::hull(mesh,p+Vec3::Z*side*620.0,&[(-1910.0,0.0),(-1900.0,90.0),(-1780.0,240.0),
                    (1780.0,240.0),(1900.0,90.0),(1910.0,0.0)],16,SHELL,0.0);
            }
        }
        Kind::MirrorArray=>{
            part(mesh,p,Vec3::new(260.0,120.0,260.0),Quat::IDENTITY,METAL,0.5);
            for i in 0..18 {
                let a=i as f32*std::f32::consts::TAU/18.0;
                strut(mesh,p,p+Vec3::new(a.cos(),0.0,a.sin())*1200.0,24.0,METAL);
            }
        }
        Kind::DeadRelay=>{
            strut(mesh,p-Vec3::X*350.0,p+Vec3::X*350.0,30.0,[0.30,0.27,0.24]);
            part(mesh,p,Vec3::new(200.0,150.0,150.0),Quat::IDENTITY,[0.30,0.27,0.24],0.0);
        }
    }
}
fn lamp(mesh:&mut Model,at:Vec3,size:Vec3,color:[f32;3]) {
    mesh.cuboid(at,size,Quat::IDENTITY,color,0.8);
}
fn foundry_frame(mesh:&mut Model) {
    let p=Vec3::ZERO;
    // Two arch ribs in separate planes carry a 6.4 km factory bridge.
    // The open web and hanging bays provide scale against clouds and mountains.
    let node=|i:usize,z:f32| {
        let u=i as f32/16.0;
        p+Vec3::new(-3200.0+6400.0*u,(u*std::f32::consts::PI).sin()*1800.0,z)
    };
    for z in [-240.0,240.0] {
        strut(mesh,p+Vec3::new(-3200.0,0.0,z),p+Vec3::new(3200.0,0.0,z),24.0,METAL);
        for i in 0..16 {
            let a=node(i,z);let b=node(i+1,z);
            strut(mesh,a,b,26.0,SHELL);
            strut(mesh,a,p+Vec3::new(b.x-p.x,0.0,z),12.0,METAL);
            strut(mesh,a,p+Vec3::new(a.x-p.x,0.0,z),8.0,COPPER);
            if i%2==0 {strut(mesh,a,node(i,-z),12.0,METAL);}
        }
    }
    // Eight sealed industrial districts, each comparable to a large shipyard.
    for bay in 0..8 {
        let x=-2800.0+bay as f32*800.0;
        let c=p+Vec3::new(x,-170.0,0.0);
        part(mesh,c,Vec3::new(650.0,220.0,520.0),Quat::IDENTITY,DARK,0.5);
        part(mesh,c+Vec3::Y*125.0,Vec3::new(700.0,35.0,600.0),Quat::IDENTITY,SHELL,0.0);
        if matches!(bay, 2 | 5) {
            // The processing bays have tall heat exchangers and a shared header.
            for dx in [-125.0, 0.0, 125.0] {
                let base = c + Vec3::new(dx, 142.0, 0.0);
                part(mesh, base + Vec3::Y * 140.0, Vec3::new(82.0, 280.0, 170.0), Quat::IDENTITY, DARK, 0.5);
                for y in [50.0, 125.0, 200.0, 275.0] {
                    part(mesh, base + Vec3::Y * y, Vec3::new(108.0, 16.0, 195.0), Quat::IDENTITY, SHELL, 0.5);
                }
            }
            strut(mesh, c + Vec3::new(-160.0, 375.0, 100.0),
                c + Vec3::new(160.0, 375.0, 100.0), 17.0, COPPER);
        } else if matches!(bay, 0 | 7) {
            // Open freight berths on the outer bays read through in silhouette.
            let out = if bay == 0 { -1.0 } else { 1.0 };
            for z in [-235.0, 235.0] {
                let a = c + Vec3::new(out * 220.0, 140.0, z);
                let b = c + Vec3::new(out * 450.0, 140.0, z);
                strut(mesh, a, b, 14.0, METAL);
                strut(mesh, a + Vec3::Y * 130.0, b, 11.0, COPPER);
                strut(mesh, a, a + Vec3::Y * 130.0, 17.0, SHELL);
            }
            part(mesh, c + Vec3::new(out * 430.0, 140.0, 0.0),
                Vec3::new(40.0, 28.0, 490.0), Quat::IDENTITY, METAL, 0.5);
        }
        // Raised ribs, service housings and recessed radiator slots break the
        // broad slabs into functional districts with readable depth at range.
        for rib in 0..5 {
            let dx=-260.0+rib as f32*130.0;
            part(mesh,c+Vec3::new(dx,148.0,0.0),Vec3::new(12.0,12.0,568.0),Quat::IDENTITY,METAL,0.5);
            if rib%2==0 {
                part(mesh,c+Vec3::new(dx,178.0,75.0),Vec3::new(80.0,52.0,150.0),Quat::IDENTITY,[0.44,0.47,0.45],0.0);
            }
        }
        for side in [-1.0,1.0] {
            for panel in 0..6 {
                let dx=-250.0+panel as f32*100.0;
                part(mesh,c+Vec3::new(dx,20.0,side*264.0),Vec3::new(82.0,124.0,7.0),Quat::IDENTITY,[0.38,0.42,0.41],0.0);
                part(mesh,c+Vec3::new(dx,-70.0,side*268.0),Vec3::new(68.0,26.0,10.0),Quat::IDENTITY,DARK,1.0);
            }
            strut(mesh,p+Vec3::new(x-290.0,0.0,side*270.0),c+Vec3::new(-290.0,-120.0,side*270.0),12.0,METAL);
            strut(mesh,p+Vec3::new(x+290.0,0.0,side*270.0),c+Vec3::new(290.0,-120.0,side*270.0),12.0,METAL);
            for deck in 0..4 {
                // Actual three-metre observation strips, not scaled-up windows.
                lamp(mesh,c+Vec3::new(0.0,-55.0+deck as f32*30.0,side*261.0),
                    Vec3::new(440.0,0.3,0.15),[0.84,0.61,0.31]);
            }
            part(mesh,c+Vec3::new(0.0,-125.0,side*145.0),Vec3::new(560.0,18.0,160.0),Quat::IDENTITY,DARK,1.0);
        }
    }
    // Four levitation pylons: visible load path into the buried field coils.
    for x in [-2850.0,-950.0,950.0,2850.0] {
        let bottom=p+Vec3::new(x,-1150.0,0.0);
        for z in [-200.0,200.0] {
            strut(mesh,p+Vec3::new(x,0.0,z),bottom+Vec3::Z*z*0.25,24.0,METAL);
        }
        part(mesh,bottom,Vec3::new(280.0,90.0,280.0),Quat::IDENTITY,SHELL,0.0);
        for side in [-1.0,1.0] {
            lamp(mesh,bottom+Vec3::new(side*141.0,0.0,0.0),Vec3::new(2.0,20.0,100.0),[0.27,0.59,0.62]);
        }
    }
    // The maintenance gantry is its own piece (`Asset::Gantry`).
}
fn habitat_spine(mesh:&mut Model) {
    let p=Vec3::ZERO;
    // Stationary central docking spine isolates the two counter-rotating drums.
    part(mesh,p,Vec3::new(4100.0,90.0,100.0),Quat::IDENTITY,METAL,0.5);
    for side in [-1.0,1.0] {
        let c=p+Vec3::Z*side*620.0;
        for x in [-1900.0,1900.0] {
            strut(mesh,p+Vec3::X*x,c+Vec3::X*x,22.0,METAL);
            part(mesh,c+Vec3::X*x,Vec3::new(90.0,150.0,150.0),Quat::IDENTITY,SHELL,0.0);
        }
    }
    // Outboard heat rejection banks stay fixed to the non-rotating spine.
    for x in [-1.0,1.0] {for z in [-1.0,1.0] {
        let at=p+Vec3::new(x*1800.0,500.0,z*600.0);
        strut(mesh,p+Vec3::X*x*1850.0,at,15.0,METAL);
        for panel in 0..4 {
            part(mesh,at+Vec3::Z*z*panel as f32*180.0,Vec3::new(500.0,8.0,155.0),
                Quat::from_rotation_z(x*0.22),DARK,1.0);
            for fin in 0..6 {
                part(mesh,at+Vec3::new(-210.0+fin as f32*84.0,9.0,z*panel as f32*180.0),
                    Vec3::new(7.0,6.0,148.0),Quat::from_rotation_z(x*0.22),METAL,0.5);
            }
        }
    }}
}
/// One pressure drum around its own axis (local X through the origin).
/// `lamps` (site key % 3) picks which window strips are lit.
fn habitat_drum(mesh:&mut Model,lamps:u32) {
    let c=Vec3::ZERO;
    super::pressure::hull(mesh,c,&[
        (-1910.0,0.0),(-1900.0,90.0),(-1870.0,170.0),(-1830.0,220.0),
        (-1780.0,240.0),(1780.0,240.0),(1830.0,220.0),(1870.0,170.0),
        (1900.0,90.0),(1910.0,0.0)],64,SHELL,0.0);
    // External standoff ribs cast their own silhouettes above the pressure
    // skin. Separated service spines replace a smooth, featureless drum.
    for rib in 0..12 {
        let angle=rib as f32*std::f32::consts::TAU/12.0;
        let radial=Vec3::new(0.0,angle.cos(),angle.sin());
        for bay in 0..6 {
            let x=-1500.0+bay as f32*600.0;
            let a=c+Vec3::X*(x-260.0)+radial*270.0;
            let b=c+Vec3::X*(x+260.0)+radial*270.0;
            strut(mesh,a,b,6.0,METAL);
            for end in [-1.0,1.0] {
                strut(mesh,c+Vec3::X*(x+end*260.0)+radial*240.0,
                    c+Vec3::X*(x+end*260.0)+radial*270.0,4.0,COPPER);
            }
            if rib%3==0 && bay%2==0 {
                super::detail::vessel(mesh,c+Vec3::X*x+radial*290.0,180.0,34.0,
                    Quat::from_rotation_x(angle),METAL);
            }
        }
    }
    let sectors=64;
    let step=std::f32::consts::TAU/sectors as f32;
    for i in 0..sectors {
        let a=i as f32*step;
        let radial=Vec3::new(0.0,a.cos(),a.sin());
        let q=Quat::from_rotation_x(a);
        for bay in 0..6 {
            let x=-1500.0+bay as f32*600.0;
            let at=c+Vec3::X*x+radial*240.0;
            if i%8==0 {
                part(mesh,at+radial*2.0,Vec3::new(550.0,3.0,14.0),q,DARK,0.5);
            }
            if (i+bay+lamps as usize).is_multiple_of(3) {
                mesh.cuboid(at+radial*6.0,Vec3::new(450.0,0.2,0.5),q,[0.79,0.61,0.32],0.65);
            }
        }
        let next=Vec3::new(0.0,(a+step).cos(),(a+step).sin());
        for x in [-1800.0,-600.0,600.0,1800.0] {
            strut(mesh,c+Vec3::X*x+radial*255.0,c+Vec3::X*x+next*255.0,9.0,METAL);
            if x.abs()>1700.0 {strut(mesh,c+Vec3::X*(x*1.055),c+Vec3::X*x+radial*240.0,6.0,COPPER);}
        }
    }
}

fn unit(key:u32,i:u32)->f32 {(crate::world::hash_u32(key^i.wrapping_mul(0x9e3779b9))>>8) as f32/16777216.0}
const PETALS:u32=18;
const PETAL_STEP:f32=std::f32::consts::TAU/PETALS as f32;
fn petal_dir(i:u32)->Vec3 {let a=i as f32*PETAL_STEP;Vec3::new(a.cos(),0.0,a.sin())}
/// The receiver stays above the mirror plane so reflected rays clear the hub.
const FOCUS:Vec3=Vec3::new(0.0,750.0,0.0);
/// A ring of sun mirrors on spokes. Most petals still hold their cant; a few are
/// stuck at the wrong angle and a few are gone, leaving bare spoke stubs.
fn mirror_pieces(day:&DayNightCycle,key:u32,sun:Vec3,out:&mut Vec<Piece>) {
    // One slow turn per few minutes; the whole ring wheels, the hub stays fixed.
    let ring=Quat::from_rotation_y(catalog::rotation_angle(day,0.5));
    out.push(Piece{asset:Asset::MirrorRing{snapped:key%7},rotation:ring,at:Vec3::ZERO});
    // Compensate the ring's spin before solving, then pose with the ring.
    let sun=ring.inverse()*sun;
    for i in 0..PETALS {
        if (i+key)%7==0 {continue;}
        let a=i as f32*PETAL_STEP;
        let radial=petal_dir(i);
        let centre=radial*1260.0;
        let to_receiver=(FOCUS-centre).normalize();
        // Reflection normal bisects the directions toward the sun and receiver.
        let normal=(sun+to_receiver).try_normalize().unwrap_or(Vec3::Y);
        let tangent=Vec3::new(-a.sin(),0.0,a.cos());
        let projected=radial-normal*radial.dot(normal);
        let x=projected.try_normalize().unwrap_or(tangent);
        let tracking=Quat::from_mat3(&glam::Mat3::from_cols(x,normal,x.cross(normal)));
        let q=if (i+key).is_multiple_of(5) {
            // Failed bearings retain their seeded mechanical jam angle.
            Quat::from_rotation_y(-a)*Quat::from_rotation_z(0.9+unit(key,i)*0.5)
        } else {tracking};
        out.push(Piece{asset:Asset::Petal,rotation:ring*q,at:ring*centre});
    }
}
/// Hub, receiver mast, spokes and ring; `snapped` (site key % 7) picks the
/// petals that are gone, each leaving a bent stub.
fn mirror_ring(mesh:&mut Model,snapped:u32) {
    let p=Vec3::ZERO;
    part(mesh,p,Vec3::new(260.0,120.0,260.0),Quat::IDENTITY,METAL,0.5);
    strut(mesh,p,FOCUS,18.0,METAL);
    part(mesh,FOCUS,Vec3::new(100.0,160.0,100.0),Quat::IDENTITY,COPPER,0.5);
    for side in [-1.0,1.0] {
        strut(mesh,p+Vec3::X*side*180.0,FOCUS-Vec3::Y*120.0,7.0,METAL);
    }
    for i in 0..PETALS {
        let radial=petal_dir(i);
        strut(mesh,p+radial*60.0,p+radial*1200.0,24.0,METAL);
        strut(mesh,p+radial*700.0,p+petal_dir(i+1)*700.0,16.0,METAL);
        if (i+snapped)%7==0 {
            // Snapped petal: only a bent stub of its frame remains.
            strut(mesh,p+radial*1200.0,p+radial*1300.0+Vec3::Y*70.0,18.0,COPPER);
        }
    }
}
/// One mirror petal around its own centre, before its tracking cant.
fn mirror_petal(mesh:&mut Model) {
    let centre=Vec3::ZERO;
    for panel in 0..8 {
        let x=-341.25+panel as f32*97.5;
        let sag=x*x/6000.0;
        let tilt=(x/3000.0).atan();
        part(mesh,centre+Vec3::new(x,sag,0.0),Vec3::new(95.0,4.0,404.0),
            Quat::from_rotation_z(tilt),[0.58,0.65,0.69],0.65);
    }
    for z in [-210.0,210.0] {
        for panel in 0..8 {
            let x0=-390.0+panel as f32*97.5;
            let x1=x0+97.5;
            strut(mesh,centre+Vec3::new(x0,x0*x0/6000.0,z),
                centre+Vec3::new(x1,x1*x1/6000.0,z),5.0,SHELL);
        }
    }
    strut(mesh,centre-Vec3::Z*210.0,centre+Vec3::Z*210.0,7.0,METAL);
}
/// A dead relay tumbling end over end: one solar wing intact, the other snapped
/// with its panels drifting off, the dish cracked and canted. No lamps.
fn dead_relay(mesh:&mut Model,key:u32) {
    let p=Vec3::ZERO;
    const WEATHERED:[f32;3]=[0.30,0.27,0.24];
    const RUST:[f32;3]=[0.38,0.22,0.12];
    strut(mesh,p-Vec3::X*350.0,p+Vec3::X*350.0,30.0,WEATHERED);
    part(mesh,p,Vec3::new(200.0,150.0,150.0),Quat::IDENTITY,WEATHERED,0.0);
    // Intact wing: arm and five panels.
    strut(mesh,p+Vec3::new(90.0,0.0,0.0),p+Vec3::new(90.0,0.0,420.0),16.0,METAL);
    for j in 0..5 {
        part(mesh,p+Vec3::new(90.0,0.0,70.0+j as f32*75.0),Vec3::new(130.0,10.0,66.0),Quat::IDENTITY,DARK,1.0);
    }
    // Snapped wing: a short stump, then panels adrift at odd angles.
    strut(mesh,p+Vec3::new(-90.0,0.0,0.0),p+Vec3::new(-90.0,10.0,-130.0),18.0,RUST);
    for j in 0..4 {
        let at=p+Vec3::new(-90.0+(unit(key,10+j)-0.5)*220.0,(unit(key,20+j)-0.5)*180.0,-200.0-j as f32*110.0);
        let q=Quat::from_euler(glam::EulerRot::XYZ,unit(key,30+j)*3.0,unit(key,40+j)*3.0,unit(key,50+j)*3.0);
        part(mesh,at,Vec3::new(130.0,10.0,66.0),q,DARK,1.0);
    }
    // Dish panels tore off in a sector, exposing ribs and the skewed receiver.
    let dish = p + Vec3::new(355.0, 25.0, 0.0);
    let pose = Quat::from_rotation_z(0.55);
    let rim = |i: u32| {
        let angle = i as f32 * std::f32::consts::TAU / 12.0;
        dish + pose * Vec3::new(angle.cos() * 95.0, 35.0, angle.sin() * 95.0)
    };
    let missing = key % 12;
    for i in 0..12 {
        let a = rim(i);
        let b = rim(i + 1);
        strut(mesh, dish, a, 4.5, WEATHERED);
        if (i + 12 - missing) % 12 >= 3 {
            strut(mesh, a, b, 5.0, RUST);
            strut(mesh, dish.lerp(a, 0.5), dish.lerp(b, 0.5), 7.0, WEATHERED);
        }
    }
    let receiver = dish + pose * Vec3::new(15.0, 80.0, -8.0);
    for i in [1, 5, 9] {
        strut(mesh, rim(i), receiver, 3.0, METAL);
    }
    part(mesh, receiver, Vec3::new(22.0, 35.0, 22.0), pose, RUST, 0.0);
    // A few loose fragments.
    for j in 0..6 {
        let at=p+Vec3::new((unit(key,60+j)-0.5)*900.0,(unit(key,70+j)-0.5)*300.0,(unit(key,80+j)-0.5)*500.0);
        part(mesh,at,Vec3::splat(12.0+unit(key,90+j)*26.0),Quat::from_rotation_y(unit(key,100+j)*3.0),WEATHERED,0.0);
    }
    // The tumble is the relay piece's pose (`pieces`).
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extent(mesh:&Model,centre:Vec3)->f32 {
        mesh.vertices.iter().map(|v|(Vec3::from_array(v.pos)-centre).length()).fold(0.0,f32::max)
    }

    #[test]
    fn mirror_array_and_dead_relay_emit_bounded_geometry() {
        let day=DayNightCycle::default();
        let c=Vec3::new(10.0,20.0,30.0);
        let mut mirror=Model::new(1.0);
        build_structure(&mut mirror,Kind::MirrorArray,&day,7,day.lighting().sun_dir.normalize(),Detail::Full,c);
        assert!(mirror.vertices.len()>1_000,"{} vertices",mirror.vertices.len());
        // Authored ring: 1.2 km spokes plus petals out to ~1.7 km.
        assert!(extent(&mirror,c)<1_800.0,"{}",extent(&mirror,c));
        let mut relay=Model::new(1.0);
        build_structure(&mut relay,Kind::DeadRelay,&day,7,Vec3::Y,Detail::Full,c);
        assert!(relay.vertices.len()>500,"{} vertices",relay.vertices.len());
        // Truss, wings, dish and drifting fragments stay within a kilometre.
        assert!(extent(&relay,c)<1_000.0,"{}",extent(&relay,c));
    }

    #[test]
    fn mirror_array_turns_with_the_orbital_clock() {
        let c=Vec3::ZERO;
        let mut a=Model::new(1.0);
        let d=DayNightCycle::default();
        build_structure(&mut a,Kind::MirrorArray,&d,7,d.lighting().sun_dir.normalize(),Detail::Full,c);
        let mut later=DayNightCycle::default();
        later.advance(20.0);
        let mut b=Model::new(1.0);
        build_structure(&mut b,Kind::MirrorArray,&later,7,later.lighting().sun_dir.normalize(),Detail::Full,c);
        assert_eq!(a.vertices.len(),b.vertices.len());
        assert!(a.vertices.iter().zip(&b.vertices).any(|(p,q)|p.pos!=q.pos),"ring did not move");
    }

    #[test]
    fn far_tier_hysteresis_does_not_flap_at_eleven() {
        let span=1_000.0_f32;
        assert_eq!(detail_for(11.0*span,span,Detail::Full),Detail::Full);
        assert_eq!(detail_for(12.5*span,span,Detail::Full),Detail::Silhouette);
        assert_eq!(detail_for(11.0*span,span,Detail::Silhouette),Detail::Silhouette);
        assert_eq!(detail_for(9.5*span,span,Detail::Silhouette),Detail::Full);
        assert_eq!(detail_for(11.0*span,span,Detail::Full),Detail::Full);
        assert_eq!(detail_for(50.0*span,0.0,Detail::Silhouette),Detail::Full);
    }

    #[test]
    fn silhouette_vertices_at_most_quarter_of_full() {
        let day=DayNightCycle::default();
        let sun=day.lighting().sun_dir.normalize();
        for kind in [Kind::Foundry,Kind::TwinHabitat,Kind::MirrorArray,Kind::DeadRelay] {
            let mut full_mesh=Model::new(1.0);
            let full=build_structure(&mut full_mesh,kind,&day,7,sun,Detail::Full,Vec3::ZERO);
            let mut sil_mesh=Model::new(1.0);
            let sil=build_structure(&mut sil_mesh,kind,&day,7,sun,Detail::Silhouette,Vec3::ZERO);
            assert!(sil>0 && full>0,"{kind:?} empty: full={full} sil={sil}");
            assert!(sil*4<=full,"{kind:?}: sil={sil} > full/4 ({full})");
        }
    }
}
