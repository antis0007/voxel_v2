@group(1) @binding(3) var indirect_tex:texture_2d<f32>;
@fragment fn fs_main(@builtin(position) pixel:vec4<f32>)->@location(0) vec4<f32>{
 let center_pixel=vec2<i32>(pixel.xy);
 let receiver=textureLoad(receiver_tex,center_pixel,0);
 if receiver.a==0.0{return vec4<f32>(0.0);}
 let water=receiver.a<0.0;
 let crystal=receiver.a< -1.5;
 if receiver.a < -2.5 || (cam.scene_seed.w & 2u) != 0u { return vec4<f32>(0.0); }
 let raw_depth=textureLoad(depth_tex,center_pixel,0);
 if raw_depth<=0.00001{return vec4<f32>(0.0);}
 let d=linear_depth(raw_depth);
 let max_depth=select(select(80.0,700.0,water),60.0,crystal);
 if d>max_depth{return vec4<f32>(0.0);}
 let dims=vec2<i32>(textureDimensions(depth_tex));
 let half_dims=vec2<i32>(textureDimensions(indirect_tex));
 // Filter individual gather texels AFTER rejecting their depth/material.
 // Bilinear sampling first blended across silhouettes before rejection.
 let half_position=(pixel.xy-1.5)*0.5;
 let base=vec2<i32>(floor(half_position));let blend=fract(half_position);
 var irradiance=vec4<f32>(0.0);var weights=0.0;
 for(var i=0;i<4;i++){
  let offset=vec2<i32>(i%2,i/2);
  let spatial=select(vec2<f32>(1.0)-blend,blend,offset!=vec2<i32>(0));
  let spatial_weight=spatial.x*spatial.y;
  if spatial_weight==0.0 {continue;}
  let tap=clamp(base+offset,vec2<i32>(0),half_dims-1);
  let full_pixel=min(tap*2+1,dims-1);
  let tap_receiver=textureLoad(receiver_tex,full_pixel,0);
  if (tap_receiver.a<0.0)!=water {continue;}
  if (tap_receiver.a< -1.5)!=crystal || tap_receiver.a < -2.5 {continue;}
  if crystal && tap_receiver.a!=receiver.a {continue;}
  if receiver.a< -2.0 && dot(reflection_normal_decode(tap_receiver.xy),reflection_normal_decode(receiver.xy))<0.94 {continue;}
  let tap_raw=textureLoad(depth_tex,full_pixel,0);
  if tap_raw<=0.00001 {continue;}
  let tap_depth=linear_depth(tap_raw);
  let w=exp(-abs(tap_depth-d)/max(0.18,d*0.003))*spatial_weight;
  irradiance+=textureLoad(indirect_tex,tap,0)*w;weights+=w;
 }
 irradiance/=max(weights,0.0001);
 if water {return vec4<f32>(irradiance.rgb,0.0);}
 // Occlude ambient energy only; direct sun and emissive light are retained.
 let delta=receiver.rgb*(irradiance.rgb-vec3<f32>(receiver.a*irradiance.a));
 return vec4<f32>(delta,0.0);
}

// Radiance from the reflected camera. Its right-handed view reverses x
// relative to the primary view. There is no screen-depth intersection.
@fragment fn fs_planar(@builtin(position) pixel: vec4<f32>) -> @location(0) vec4<f32> {
    let at = vec2<i32>(pixel.xy);
    let receiver = textureLoad(receiver_tex, at, 0);
    if receiver.a >= -2.5 { return vec4<f32>(0.0); }
    let raw = textureLoad(depth_tex, at, 0);
    if raw <= 0.00001 { return vec4<f32>(0.0); }
    let size = vec2<f32>(textureDimensions(depth_tex));
    let uv = vec2<f32>(1.0 - pixel.x / size.x, pixel.y / size.y);
    let normal = reflection_normal_decode(receiver.xy);
    let view = normalize(-view_position_at(at, linear_depth(raw)));
    let fresnel = mix(COPPER_F0, vec3<f32>(1.0), pow(1.0 - clamp(dot(normal, view), 0.0, 1.0), 5.0));
    let spread = receiver.z * receiver.z * 0.060;
    let step_uv = vec2<f32>(size.y / size.x, 1.0) * spread;
    let offsets = array<vec2<f32>, 8>(
        vec2<f32>(1,0), vec2<f32>(-1,0), vec2<f32>(0,1), vec2<f32>(0,-1),
        vec2<f32>(0.7,0.7), vec2<f32>(0.7,-0.7), vec2<f32>(-0.7,-0.7), vec2<f32>(-0.7,0.7));
    var radiance = textureSampleLevel(indirect_tex, linear_sampler, uv, 0.0).rgb * 0.36;
    for (var i = 0u; i < 8u; i++) {
        radiance += textureSampleLevel(indirect_tex, linear_sampler, uv + offsets[i] * step_uv, 0.0).rgb * 0.08;
    }
    let weight = clamp(-receiver.a - 3.0, 0.0, 1.0);
    return vec4<f32>(radiance * fresnel * weight, 0.0);
}
