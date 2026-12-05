// Shared editable-volume optics. optical_word() is supplied by each pass.
// References: GGG Subsurface Refraction (2021), Khronos KHR_materials_volume,
// PBRT v4 Dielectric BSDF. Artistic cleavage layers follow shared material coordinates.
// https://www.pathofexile.com/forum/view-thread/3207410
// https://www.pbr-book.org/4ed/Reflection_Models/Dielectric_BSDF
// Layout: origin/dimension, eight RGBA palette entries, 64^3 four-bit cells,
// then one packed signed cut-distance / RGB565 word per cell (1152 KiB total).
// One primary segment (64 crossings), at most one TIR segment (32), no history.
const OPTICAL_HEADER: u32 = 192u*192u*192u/32u + 48u*48u*48u/32u
    + 1u + 262144u*3u + 1024u*4u + 512u*1040u;
fn optical_material(cell: vec3<i32>) -> u32 {
    let origin=vec3<i32>(bitcast<i32>(optical_word(0u)),bitcast<i32>(optical_word(1u)),bitcast<i32>(optical_word(2u)));
    let dim=i32(optical_word(3u));let q=cell-origin;
    if dim!=64 || any(q<vec3<i32>(0)) || any(q>=vec3<i32>(dim)) {return 15u;}
    let index=u32(q.x+dim*(q.z+dim*q.y));
    return (optical_word(100u+index/8u)>>((index%8u)*4u))&15u;
}
fn optical_medium(code:u32)->u32 {
    if code==2u {return 2u;}
    if code==1u || (code>=3u && code<=7u) {return 1u;}
    return code;
}
fn optical_tint(code:u32)->vec3<f32> {
    let at=4u+min(code,7u)*4u;
    let c=vec3<f32>(bitcast<f32>(optical_word(at)),bitcast<f32>(optical_word(at+1u)),bitcast<f32>(optical_word(at+2u)));
    return select(c/12.92,pow((c+0.055)/1.055,vec3<f32>(2.4)),c>vec3<f32>(0.04045));
}
fn optical_absorption(code:u32)->vec3<f32> {
    if code==2u {return vec3<f32>(0.55,0.13,0.055);}
    // Artist tint is a transmission colour at 1.25 metres, not a surface pigment.
    return -log(clamp(optical_tint(code)*0.88+0.12,vec3<f32>(0.025),vec3<f32>(0.98)))/1.25;
}
fn optical_scattering(code:u32)->f32 {
    // Clear bulk with discrete buried inclusions. Ice has more microbubbles.
    return select(0.12,0.34,code==2u);
}
fn optical_extinction(code:u32)->vec3<f32> {
    return optical_absorption(code)+vec3<f32>(optical_scattering(code));
}
fn optical_ior(code:u32)->f32 {return select(1.54,1.31,code==2u);}
fn optical_fresnel(cosine:f32,eta:f32)->f32 {
    let c=clamp(abs(cosine),0.0,1.0);
    let sin2=eta*eta*(1.0-c*c);
    if sin2>=1.0 {return 1.0;}
    let t=sqrt(max(1.0-sin2,0.0));
    let rs=(eta*c-t)/max(eta*c+t,1e-6);
    let rp=(c-eta*t)/max(c+eta*t,1e-6);
    return (rs*rs+rp*rp)*0.5;
}
fn optical_axis(ray:f32,origin:f32,cell:i32)->vec3<f32> {
    if abs(ray)<1e-6 {return vec3<f32>(0.0,1e20,1e20);}
    let step=select(-1.0,1.0,ray>0.0);
    return vec3<f32>(step,(f32(cell)+select(0.0,1.0,ray>0.0)-origin)/ray,abs(1.0/ray));
}
struct CrystalBoundary { position:vec3<f32>, normal:vec3<f32>, metres:f32, valid:f32, open:f32 };
fn crystal_boundary(start:vec3<f32>,ray:vec3<f32>,medium:u32,scale:f32,budget:i32)->CrystalBoundary {
    let origin=start/scale;var cell=vec3<i32>(floor(origin));
    if optical_medium(optical_material(cell))!=medium {return CrystalBoundary(start,vec3<f32>(0),0.0,0.0,0.0);}
    let x=optical_axis(ray.x,origin.x,cell.x);let y=optical_axis(ray.y,origin.y,cell.y);let z=optical_axis(ray.z,origin.z,cell.z);
    let step=vec3<i32>(i32(x.x),i32(y.x),i32(z.x));var next=vec3<f32>(x.y,y.y,z.y);let delta=vec3<f32>(x.z,y.z,z.z);
    for(var i=0;i<64;i++){
        if i>=budget {break;}
        let distance=min(next.x,min(next.y,next.z));
        if distance*scale>8.0 {break;}
        let crossed=next<=vec3<f32>(distance+1e-5);
        // At an edge use one actual face, never an invented diagonal interface.
        var normal=vec3<f32>(0,0,f32(step.z));
        if crossed.y {normal=vec3<f32>(0,f32(step.y),0);}
        if crossed.x {normal=vec3<f32>(f32(step.x),0,0);}
        cell+=select(vec3<i32>(0),step,crossed);next+=select(vec3<f32>(0),delta,crossed);
        let found=optical_material(cell);
        if found==15u {break;}
        if optical_medium(found)!=medium {
            return CrystalBoundary(start+ray*distance*scale,normal,distance*scale,1.0,select(0.0,1.0,found==0u));
        }
    }
    return CrystalBoundary(start,vec3<f32>(0),0.0,0.0,0.0);
}

fn optical_cut(cell:vec3<i32>)->f32 {
    let origin=vec3<i32>(bitcast<i32>(optical_word(0u)),bitcast<i32>(optical_word(1u)),bitcast<i32>(optical_word(2u)));
    let q=cell-origin;
    if any(q<vec3<i32>(0)) || any(q>=vec3<i32>(64)) {return 32.0;}
    let index=u32(q.x+64*(q.z+64*q.y));
    let word=optical_word(100u+32768u+index);
    return f32(bitcast<i32>((word&65535u)<<16u)>>16)/1024.0;
}
fn optical_entry_material(point:vec3<f32>,normal:vec3<f32>,scale:f32)->u32 {
    let code=optical_material(vec3<i32>(floor(point/scale-normal*0.004)));
    if code==1u || code==2u || (code>=3u && code<=7u) {return code;}
    // The cut surface interpolates voxel-centre samples; it can lie in the
    // outer half of an air cell. Only an adjacent installed sample may own it.
    let base=vec3<i32>(floor(point/scale-0.5));
    for(var i=0u;i<8u;i++){
        let c=base+vec3<i32>(i32(i&1u),i32((i>>1u)&1u),i32((i>>2u)&1u));
        let candidate=optical_material(c);
        if candidate>=3u && candidate<=7u && optical_cut(c)<0.0 {return candidate;}
    }
    return 15u;
}
// Freudenthal tetrahedra, exactly the six used by mesh/hedron.rs. The gradient
// is constant inside each tetrahedron; ray/iso-surface intersection is analytic.
fn optical_cut_mirror(cell:vec3<i32>)->u32 {
    let count=min(u32(bitcast<f32>(optical_word(7u))),16u);
    let point=vec3<f32>(cell)+1.0;
    for(var i=0u;i<16u;i++){
        if i>=count {break;}
        let at=36u+i*4u;
        let centre=vec3<f32>(bitcast<f32>(optical_word(at)),bitcast<f32>(optical_word(at+1u)),bitcast<f32>(optical_word(at+2u)));
        let radius=bitcast<f32>(optical_word(at+3u));
        if all(abs(point-centre)<=vec3<f32>(radius+3.0)){
            let mirror=point<centre;
            return select(0u,1u,mirror.x)|select(0u,2u,mirror.y)|select(0u,4u,mirror.z);
        }
    }
    return 0u;
}
fn optical_cut_plane(values:array<f32,8>,fraction:vec3<f32>,mirror:u32)->vec4<f32> {
    let flip=vec3<bool>((mirror&1u)!=0u,(mirror&2u)!=0u,(mirror&4u)!=0u);
    let oriented=select(fraction,1.0-fraction,flip);
    var a=0u;var b=1u;var c=2u;
    if oriented[a]<oriented[b] {let t=a;a=b;b=t;}
    if oriented[b]<oriented[c] {let t=b;b=c;c=t;}
    if oriented[a]<oriented[b] {let t=a;a=b;b=t;}
    let ia=1u<<a;let iab=ia|(1u<<b);
    var gradient=vec3<f32>(0);
    gradient[a]=values[ia^mirror]-values[mirror];
    gradient[b]=values[iab^mirror]-values[ia^mirror];
    gradient[c]=values[7u^mirror]-values[iab^mirror];
    return vec4<f32>(gradient*select(vec3<f32>(1),vec3<f32>(-1),flip),
        values[mirror]+dot(gradient,select(vec3<f32>(0),vec3<f32>(1),flip)));
}
fn hedron_boundary(start:vec3<f32>,ray:vec3<f32>,scale:f32,budget:i32)->CrystalBoundary {
    let origin=start/scale-0.5;var cell=vec3<i32>(floor(origin));
    let ax=optical_axis(ray.x,origin.x,cell.x);let ay=optical_axis(ray.y,origin.y,cell.y);let az=optical_axis(ray.z,origin.z,cell.z);
    let step=vec3<i32>(i32(ax.x),i32(ay.x),i32(az.x));
    var next=vec3<f32>(ax.y,ay.y,az.y);let delta=vec3<f32>(ax.z,ay.z,az.z);
    var begin=0.0;
    for(var iteration=0;iteration<64;iteration++){
        if iteration>=budget {break;}
        let end=min(next.x,min(next.y,next.z));
        if end*scale>8.0 {break;}
        var values:array<f32,8>;var low=32.0;var high=-32.0;
        for(var i=0u;i<8u;i++){
            values[i]=optical_cut(cell+vec3<i32>(i32(i&1u),i32((i>>1u)&1u),i32((i>>2u)&1u)));
            low=min(low,values[i]);high=max(high,values[i]);
        }
        if high>=31.999 {break;} // Unknown is never treated as a visible exit.
        if high>=0.0 && low<0.0 {
            let local=origin-vec3<f32>(cell);
            let mirror=optical_cut_mirror(cell);
            let flip=vec3<bool>((mirror&1u)!=0u,(mirror&2u)!=0u,(mirror&4u)!=0u);
            let oriented=select(local,1.0-local,flip);
            let oriented_ray=ray*select(vec3<f32>(1),vec3<f32>(-1),flip);
            // Crossings in the same mirrored tetrahedra used by the mesher.
            var cuts=array<f32,5>(begin,end,end,end,end);
            let pairs=array<vec2<u32>,3>(vec2<u32>(0,1),vec2<u32>(0,2),vec2<u32>(1,2));
            for(var i=0u;i<3u;i++){
                let a=pairs[i].x;let b=pairs[i].y;
                if abs(oriented_ray[a]-oriented_ray[b])>1e-6 {
                    cuts[i+2u]=clamp((oriented[b]-oriented[a])/(oriented_ray[a]-oriented_ray[b]),begin,end);
                }
            }
            for(var i=0u;i<4u;i++){for(var j=0u;j<4u-i;j++){
                if cuts[j]>cuts[j+1u] {let t=cuts[j];cuts[j]=cuts[j+1u];cuts[j+1u]=t;}
            }}
            for(var segment=0u;segment<4u;segment++){
                let lo=cuts[segment];let hi=cuts[segment+1u];
                if hi-lo<1e-6 {continue;}
                let plane=optical_cut_plane(values,local+ray*((lo+hi)*0.5),mirror);
                let slope=dot(plane.xyz,ray);
                if slope<=1e-6 {continue;}
                let distance=-(dot(plane.xyz,local)+plane.w)/slope;
                if distance<lo-1e-5 || distance>hi+1e-5 {continue;}
                let normal=normalize(plane.xyz);let position=start+ray*distance*scale;
                let outside=optical_material(vec3<i32>(floor(position/scale+normal*0.008)));
                if outside==15u {return CrystalBoundary(start,normal,0.0,0.0,0.0);}
                let open=outside==0u || (outside>=3u && outside<=7u);
                return CrystalBoundary(position,normal,distance*scale,1.0,select(0.0,1.0,open));
            }
        }
        let crossed=next<=vec3<f32>(end+1e-5);
        cell+=select(vec3<i32>(0),step,crossed);
        next+=select(vec3<f32>(0),delta,crossed);begin=end;
    }
    return CrystalBoundary(start,vec3<f32>(0),0.0,0.0,0.0);
}
fn material_boundary(start:vec3<f32>,ray:vec3<f32>,code:u32,scale:f32,budget:i32)->CrystalBoundary {
    if code>=3u && code<=7u {return hedron_boundary(start,ray,scale,budget);}
    return crystal_boundary(start,ray,optical_medium(code),scale,budget);
}

struct CrystalRay {
    exit:vec3<f32>, direction:vec3<f32>, metres:f32, weight:f32, valid:f32,
    first_ray:vec3<f32>, first_length:f32, bounce_ray:vec3<f32>, bounce_length:f32,
};
fn crystal_transport(entry:vec3<f32>,incident:vec3<f32>,normal:vec3<f32>,code:u32,scale:f32)->CrystalRay {
    let ior=optical_ior(code);let n=select(normal,-normal,dot(normal,incident)>0.0);
    let ray=refract(incident,n,1.0/ior);
    var result=CrystalRay(entry,ray,0.0,0.0,0.0,ray,0.0,vec3<f32>(0),0.0);
    if dot(ray,ray)<0.5 {return result;}
    let first=material_boundary(entry-n*(scale*0.004),ray,code,scale,64);
    if first.valid==0.0 {return result;}
    result.first_length=first.metres;result.metres=first.metres;result.exit=first.position;
    result.valid=1.0;
    var exit_ray=refract(ray,-first.normal,ior);
    var exit_cos=dot(ray,first.normal);var open=first.open;
    if dot(exit_ray,exit_ray)<0.5 {
        let bounce=reflect(ray,first.normal);
        let second=material_boundary(first.position-first.normal*(scale*0.004),bounce,code,scale,32);
        if second.valid==0.0 {result.valid=0.0;return result;}
        result.bounce_ray=bounce;result.bounce_length=second.metres;result.metres+=second.metres;result.exit=second.position;
        exit_ray=refract(bounce,-second.normal,ior);exit_cos=dot(bounce,second.normal);open=second.open;
        if dot(exit_ray,exit_ray)<0.5 {return result;}
    }
    result.direction=normalize(exit_ray);
    result.weight=(1.0-optical_fresnel(-dot(incident,n),1.0/ior))*(1.0-optical_fresnel(exit_cos,ior))*open;
    return result;
}
fn optical_hash(p:vec3<f32>)->f32 {
    var q=fract(p*0.1031);q+=dot(q,q.yzx+33.33);return fract((q.x+q.y)*q.z);
}
fn optical_noise(p:vec3<f32>)->f32 {
    let c=floor(p);let t=fract(p);let u=t*t*(3.0-2.0*t);
    return mix(mix(mix(optical_hash(c),optical_hash(c+vec3<f32>(1,0,0)),u.x),
                   mix(optical_hash(c+vec3<f32>(0,1,0)),optical_hash(c+vec3<f32>(1,1,0)),u.x),u.y),
               mix(mix(optical_hash(c+vec3<f32>(0,0,1)),optical_hash(c+vec3<f32>(1,0,1)),u.x),
                   mix(optical_hash(c+vec3<f32>(0,1,1)),optical_hash(c+vec3<f32>(1,1,1)),u.x),u.y),u.z);
}
fn optical_crack(uv:vec2<f32>,footprint:f32)->f32 {
    let cell=floor(uv);let f=fract(uv);var first=1e5;var second=1e5;
    for(var y= -1;y<=1;y++){for(var x= -1;x<=1;x++){
        let d=vec2<f32>(f32(x),f32(y));
        let jitter=vec2<f32>(optical_hash(vec3<f32>(cell+d,17)),optical_hash(vec3<f32>(cell+d,63)));
        let r=d+0.15+jitter*0.7-f;let distance=dot(r,r);
        second=min(second,max(first,distance));first=min(first,distance);
    }}
    let edge=(sqrt(second)-sqrt(first))*0.5;
    let width=max(footprint,0.0025);
    let line=1.0-smoothstep(0.0025,0.0025+width,edge);
    return line*(0.0025/(0.0025+width))*(1.0-smoothstep(0.12,0.35,footprint));
}
// Oblique sheets, not a separate sliding texture on each exterior face.
fn crystal_interior(entry:vec3<f32>,ray:vec3<f32>,depth:f32,footprint:f32,ice:bool)->vec2<f32> {
    let planes=array<vec3<f32>,2>(normalize(vec3<f32>(0.73,0.61,-0.31)),normalize(vec3<f32>(-0.24,0.84,0.49)));
    var fracture=0.0;
    for(var i=0u;i<2u;i++){
        let n=planes[i];let spacing=select(0.78,0.85,ice)+f32(i)*0.63;
        let phase=dot(entry,n)+f32(i)*0.73;let slope=dot(ray,n);
        if abs(slope)<0.035 {continue;}
        let plane=(floor(phase/spacing)+select(0.0,1.0,slope>0.0))*spacing;
        let d=(plane-phase)/slope;
        if d<0.018 || d>=depth-0.018 {continue;}
        let p=entry+ray*d;let tangent=normalize(cross(n,vec3<f32>(0,0,1)));let bitangent=cross(n,tangent);
        let uv_scale=select(1.1,1.9,ice);
        let uv=vec2<f32>(dot(p,tangent),dot(p,bitangent))*uv_scale;
        // Project the pixel footprint onto the buried plane, including grazing views.
        let sheet_footprint=footprint*uv_scale/abs(slope);
        let boundary=smoothstep(0.018,0.055,d)*smoothstep(0.018,0.055,depth-d)
            *smoothstep(0.035,0.065,abs(slope));
        let mask=smoothstep(0.35,0.64,optical_noise(p*0.8+f32(i)*19.0));
        let crack=optical_crack(uv,sheet_footprint);
        // A quiet sheet catches grazing light; narrow branches mark its fracture.
        // Ice fractures are faint; at gem weight they read as a drawn vector net.
        fracture+=(0.018+crack*select(1.05,0.35,ice))*mask*exp(-d*0.36)*(0.8-f32(i)*0.25)*boundary;
        if ice {
            // Sparse trapped bubbles on a buried sheet, never on the outer face.
            let bubble_uv=uv*5.0;let cell=floor(bubble_uv);
            let seed=optical_hash(vec3<f32>(cell,f32(i)+41.0));
            let centre=vec2<f32>(0.25+seed*0.5,0.25+optical_hash(vec3<f32>(cell,73))*0.5);
            let radius=length((fract(bubble_uv)-centre)*vec2<f32>(1.0,0.6));
            let aa=max(sheet_footprint*5.0,0.009);
            // Filter both sides of the rim and fade unresolved cells instead of
            // widening tiny bubbles into bright blobs at shallow angles.
            let outer=1.0-smoothstep(0.055-aa,0.055+aa,radius);
            let inner=1.0-smoothstep(0.025-aa,0.025+aa,radius);
            let bubble=max(outer-inner,0.0)*(1.0-smoothstep(0.055,0.18,aa));
            fracture+=bubble*select(0.0,0.22,seed>0.87)*exp(-d*0.55)*(1.0-smoothstep(0.04,0.12,footprint))*boundary;
        }
    }
    // Three-point quadrature samples the traversed volume, rather than moving
    // all cloudiness with one midpoint. This remains a bounded approximation.
    let nodes=array<f32,3>(0.1127016654,0.5,0.8872983346);
    let weights=array<f32,3>(0.2777777778,0.4444444444,0.2777777778);
    var density=0.0;
    for(var j=0u;j<3u;j++){
        let p=entry+ray*depth*nodes[j];
        density+=weights[j]*smoothstep(0.51,0.76,optical_noise(p*0.72+vec3<f32>(11,3,9)));
    }
    let cloudy=density*(1.0-exp(-depth));
    return vec2<f32>(clamp(fracture,0.0,0.75),cloudy);
}
fn optical_frost(p:vec3<f32>,code:u32)->f32 {
    if code!=2u {return 0.0;}
    return smoothstep(0.62,0.80,optical_noise(p*0.72+vec3<f32>(1,7,3)) + (optical_noise(p*5.0)-0.5)*0.11);
}
fn optical_environment(direction:vec3<f32>,sky_access:f32)->vec3<f32> {
    let height=smoothstep(-0.08,0.70,direction.y);
    let sky=mix(light.sky_horizon_reserved.rgb,light.sky_top_saturation.rgb,height);
    return max(sky,vec3<f32>(0))*clamp(sky_access,0.0,1.0);
}

// Cut-space radius of the hedron's own bipyramid: 1 on the outer facets, 0 on the axis.
fn vivid_core(tint:vec3<f32>)->vec3<f32> {
    return clamp(mix(vec3<f32>(dot(tint,vec3<f32>(0.2126,0.7152,0.0722))),tint,1.55),vec3<f32>(0.0),vec3<f32>(1.0));
}
// Half-width factor of the cut per element (Fire, Frost, Shock, Toxic, Wet): engine_worldgen::hedrons::surface_distance.
fn hedron_k(code:u32)->f32 {
    var width=array<f32,5>(0.95,1.10,1.0,1.05,1.15);
    return 1.41421356/width[clamp(code,3u,7u)-3u];
}
fn hedron_radial(q:vec3<f32>,k:f32)->f32 {
    return max(abs(q.x),abs(q.z))*k+abs(q.y);
}
// Nearest installed hedron: xyz centre in metres, w cut radius in metres (0 when none is near).
fn hedron_site(entry:vec3<f32>,scale:f32)->vec4<f32> {
    let count=min(u32(bitcast<f32>(optical_word(7u))),16u);
    var site=vec4<f32>(0);
    var best=1e10;
    for(var i=0u;i<count;i++){
        let at=36u+i*4u;
        let c=vec3<f32>(bitcast<f32>(optical_word(at)),bitcast<f32>(optical_word(at+1u)),bitcast<f32>(optical_word(at+2u)))*scale;
        let r=bitcast<f32>(optical_word(at+3u))*scale;
        let d=distance(c,entry);
        if d<best && d<=r*1.6+scale {best=d;site=vec4<f32>(c,r);}
    }
    return site;
}
// The cut is eight exact planes (k|x|+|y|=r and k|z|+|y|=r). The meshed triangles come from a sampled field and bevel the
// creases by about half a voxel; shading and refraction use the exact facet normal instead, blended only across one pixel at
// each crease, so facets stay perfectly flat and the edges stay sharp. Far from the cut surface (the root column) the mesh normal stays.
fn hedron_exact_normal(entry:vec3<f32>,mesh_normal:vec3<f32>,code:u32,footprint:f32,scale:f32)->vec3<f32> {
    let site=hedron_site(entry,scale);
    if site.w<=0.0 {return mesh_normal;}
    let q=(entry-site.xyz)/site.w;
    let k=hedron_k(code);
    let level=max(abs(q.x),abs(q.z))*k+abs(q.y);
    let near=1.0-smoothstep(0.08,0.16,abs(level-1.0));
    if near<=0.0 {return mesh_normal;}
    let aa=max(footprint/site.w,0.003);
    let across=smoothstep(-aa,aa,(abs(q.x)-abs(q.z))*k);
    let up=clamp(q.y/aa,-1.0,1.0);
    let sx=select(-1.0,1.0,q.x>=0.0);
    let sz=select(-1.0,1.0,q.z>=0.0);
    let plane_x=normalize(vec3<f32>(sx*k,up,0.0));
    let plane_z=normalize(vec3<f32>(0.0,up,sz*k));
    var facet=normalize(mix(plane_z,plane_x,across));
    if dot(facet,mesh_normal)<0.0 {facet=-facet;}
    return normalize(mix(mesh_normal,facet,near));
}
// Depth of a cut crystal: nested phantom shells of its own octahedral cut, seen through refraction and lit only where
// the refracted ray grazes them (their outlines, not filled bands); thin facet-ridge lines on the entry surface; and a
// core that is brighter along the axis, integrated over the measured path. Every term is smooth and filtered by the
// pixel footprint, so nothing is palette-quantised or flickers with distance. x: sharp light (ridges, shell outlines),
// y: soft core light.
fn hedron_depth(entry:vec3<f32>,ray:vec3<f32>,length_m:f32,footprint:f32,code:u32,scale:f32)->vec2<f32> {
    let site=hedron_site(entry,scale);
    let centre=site.xyz;
    let radius=site.w;
    let k=hedron_k(code);
    if radius<=0.0 || length_m<=0.0 {return vec2<f32>(0);}
    let q0=(entry-centre)/radius;
    let aa=max(footprint/radius*1.5,0.004);
    // Ridge lines where two facets meet (|x|=|z|) and the equator (y=0): bright, about a pixel wide at any range.
    let ridge_xz=1.0-smoothstep(0.0,aa*2.0,abs(abs(q0.x)-abs(q0.z)));
    let ridge_eq=1.0-smoothstep(0.0,aa*2.0,abs(q0.y));
    let on_surface=1.0-smoothstep(0.0,0.10,abs(hedron_radial(q0,k)-1.0));
    var sharp=(ridge_xz*select(0.0,1.0,max(abs(q0.x),abs(q0.z))>0.04)+ridge_eq)*on_surface*0.55;
    // March the refracted segment through the cut field.
    var soft=0.0;
    let steps=14;
    let dt=length_m/f32(steps)/radius;
    var previous=hedron_radial(q0,k);
    for(var i=1;i<=steps;i++){
        let q=q0+ray*(f32(i)*dt);
        let f=hedron_radial(q,k);
        // Core density: brightest on the axis, fading smoothly to the facets.
        soft+=exp(-f*2.6)*dt;
        for(var s=0;s<3;s++){
            let level=0.30+0.24*f32(s);
            if (previous-level)*(f-level)<0.0 {
                // Gradient of the cut field at the crossing; a grazing ray lights the shell's outline.
                let g=normalize(vec3<f32>(select(0.0,sign(q.x)*1.41421356,abs(q.x)>=abs(q.z)),sign(q.y),select(0.0,sign(q.z)*1.41421356,abs(q.z)>abs(q.x))));
                let graze=1.0-smoothstep(0.0,0.42,abs(dot(g,ray)));
                sharp+=(0.05+0.40*graze)*(1.0-0.22*f32(s));
            }
        }
        previous=f;
    }
    let near=1.0-smoothstep(0.045,0.30,footprint);
    return vec2<f32>(min(sharp,1.2)*near,min(soft*0.9,0.8));
}

fn optical_layers(entry:vec3<f32>,path:CrystalRay,footprint:f32,code:u32,scale:f32)->vec2<f32> {
    if code>=3u && code<=7u {
        return hedron_depth(entry,path.first_ray,path.first_length,footprint,code,scale);
    }
    let ice=code==2u;
    var features=crystal_interior(entry,path.first_ray,path.first_length,footprint,ice);
    if path.bounce_length>0.0 {
        features+=crystal_interior(entry+path.first_ray*path.first_length,path.bounce_ray,path.bounce_length,footprint,ice)
            *exp(-path.first_length*0.45);
    }
    return min(features,vec2<f32>(0.9));
}


fn optical_backdrop(start:vec3<f32>,ray:vec3<f32>,scale:f32,sky:f32,sun:vec3<f32>,moon:vec3<f32>,environment_ray:vec3<f32>)->vec3<f32> {
    let origin=start/scale;var cell=vec3<i32>(floor(origin));
    let ax=optical_axis(ray.x,origin.x,cell.x);let ay=optical_axis(ray.y,origin.y,cell.y);let az=optical_axis(ray.z,origin.z,cell.z);
    let step=vec3<i32>(i32(ax.x),i32(ay.x),i32(az.x));var next=vec3<f32>(ax.y,ay.y,az.y);let delta=vec3<f32>(ax.z,ay.z,az.z);
    var normal=-ray;var distance=0.0;
    for(var i=0;i<40;i++){
        let code=optical_material(cell);
        if code==15u {break;}
        if code==8u {
            let grid=vec3<i32>(bitcast<i32>(optical_word(0u)),bitcast<i32>(optical_word(1u)),bitcast<i32>(optical_word(2u)));
            let q=cell-grid;let index=u32(q.x+64*(q.z+64*q.y));
            let rgb=optical_word(100u+32768u+index)>>16u;
            let srgb=vec3<f32>(f32((rgb>>11u)&31u)/31.0,f32((rgb>>5u)&63u)/63.0,f32(rgb&31u)/31.0);
            let albedo=select(srgb/12.92,pow((srgb+0.055)/1.055,vec3<f32>(2.4)),srgb>vec3<f32>(0.04045));
            let hit=start+ray*distance*scale;
            // Coarse hidden-surface radiance. Visible scene hits replace this
            // with the fully shaded pixel in the gather pass.
            var irradiance=(light.sky_horizon_reserved.rgb*0.30
                +light.sun_color_daylight.rgb*light.sun_dir_intensity.w*(0.08+max(dot(normal,sun),0.0))*0.60
                +light.moon_color_twilight.rgb*light.moon_dir_intensity.w*max(dot(normal,moon),0.0))*sky;
            let count=min(u32(light.torch_meta.x),16u);
            for(var j=0u;j<16u;j++){
                if j>=count {break;}
                let source=light.torch_positions[j];let power=light.torch_colors[j];
                let d=source.xyz-hit;let d2=dot(d,d);let radius2=source.w*source.w;
                if d2>=radius2 || radius2<=0.0 {continue;}
                let falloff=pow(max(1.0-d2/radius2,0.0),2.0)/max(d2,0.08);
                irradiance+=power.rgb*power.w*falloff*(0.15+max(dot(normal,normalize(d)),0.0))*0.08*(0.9/max(light.ambient_exposure.w,0.01));
            }
            let held=light.held_torch_pos_radius.xyz-hit;let hd2=dot(held,held);
            if hd2<light.held_torch_pos_radius.w*light.held_torch_pos_radius.w {
                irradiance+=light.held_torch_color_strength.rgb*light.held_torch_color_strength.w
                    *(0.15+max(dot(normal,normalize(held)),0.0))*0.06/max(hd2,0.08)*(0.9/max(light.ambient_exposure.w,0.01));
            }
            return albedo*irradiance;
        }
        distance=min(next.x,min(next.y,next.z));
        if distance*scale>10.0 {break;}
        let crossed=next<=vec3<f32>(distance+1e-5);
        normal=vec3<f32>(0,0,-f32(step.z));
        if crossed.y {normal=vec3<f32>(0,-f32(step.y),0);}
        if crossed.x {normal=vec3<f32>(-f32(step.x),0,0);}
        cell+=select(vec3<i32>(0),step,crossed);next+=select(vec3<f32>(0),delta,crossed);
    }
    return optical_environment(environment_ray,sky);
}

fn optical_cut_at(point:vec3<f32>)->f32 {
    let q=point-0.5;let cell=vec3<i32>(floor(q));
    var values:array<f32,8>;
    for(var i=0u;i<8u;i++){
        values[i]=optical_cut(cell+vec3<i32>(i32(i&1u),i32((i>>1u)&1u),i32((i>>2u)&1u)));
    }
    let f=fract(q);let plane=optical_cut_plane(values,f,optical_cut_mirror(cell));
    return dot(plane.xyz,f)+plane.w;
}
// Direct-light transport for an optical receiver. The box hierarchy remains
// the fast path for opaque receivers. Three cut samples resolve partial cells;
// Beer attenuation replaces binary self-shadowing on polished oblique facets.
fn optical_light_transmission(start_v:vec3<f32>,end_v:vec3<f32>,scale:f32)->vec4<f32> {
    let delta=end_v-start_v;let length_v=length(delta);
    if length_v<0.01 {return vec4<f32>(1);}
    let ray=delta/length_v;var cell=vec3<i32>(floor(start_v));let end=vec3<i32>(floor(end_v));
    let ax=optical_axis(ray.x,start_v.x,cell.x);let ay=optical_axis(ray.y,start_v.y,cell.y);let az=optical_axis(ray.z,start_v.z,cell.z);
    let step=vec3<i32>(i32(ax.x),i32(ay.x),i32(az.x));var next=vec3<f32>(ax.y,ay.y,az.y);let stride=vec3<f32>(ax.z,ay.z,az.z);
    var begin=0.0;var optical_depth=vec3<f32>(0);
    for(var i=0;i<48;i++){
        if all(cell==end) {return vec4<f32>(exp(-optical_depth),1);}
        let code=optical_material(cell);
        if code==15u {return vec4<f32>(exp(-optical_depth),0);}
        if code==8u && i!=0 {return vec4<f32>(0,0,0,1);}
        let finish=min(length_v,min(next.x,min(next.y,next.z)));
        if optical_medium(code)==1u || code==2u {
            var fraction=1.0;
            if code>=3u && code<=7u {
                let span=finish-begin;
                let a=optical_cut_at(start_v+ray*(begin+span*0.167));
                let b=optical_cut_at(start_v+ray*(begin+span*0.500));
                let c=optical_cut_at(start_v+ray*(begin+span*0.833));
                fraction=((1.0-smoothstep(-0.025,0.025,a))+(1.0-smoothstep(-0.025,0.025,b))+(1.0-smoothstep(-0.025,0.025,c)))/3.0;
            }
            optical_depth+=optical_extinction(code)*(finish-begin)*scale*fraction;
        }
        if finish>=length_v {return vec4<f32>(exp(-optical_depth),1);}
        let crossed=next<=vec3<f32>(finish+1e-5);
        cell+=select(vec3<i32>(0),step,crossed);next+=select(vec3<f32>(0),stride,crossed);begin=finish;
    }
    return vec4<f32>(exp(-optical_depth),0);
}

