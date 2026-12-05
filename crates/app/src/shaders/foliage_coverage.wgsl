// Use the same atlas projection and density in colour and shadow. A face-local
// projection resets the paint direction at each step of the voxel shell.
fn foliage_species(block: u32) -> i32 {
    switch block {
        case 15u: { return 0; }
        case 16u: { return 1; }
        case 28u: { return 2; }
        case 274u: { return 3; }
        case 279u: { return 4; }
        default: { return -1; }
    }
}

const CROWN_U: vec3<f32> = vec3<f32>(0.8, 0.23, -0.55);
const CROWN_V: vec3<f32> = vec3<f32>(0.24, 0.70, 0.63);

// One skewed orthonormal basis. A single planar projection stretches the paint
// without limit on any slope facing edge-on to it, so the atlas is blended over
// the three planes of this basis: the plane whose normal is closest to the
// surface normal carries most of the weight, and no surface is edge-on to all.
const CROWN_N1: vec3<f32> = vec3<f32>(0.546, -0.656, 0.521);
const CROWN_N2: vec3<f32> = vec3<f32>(-0.690, 0.0, 0.723);
const CROWN_N3: vec3<f32> = vec3<f32>(-0.474, -0.754, -0.453);

fn foliage_vertex_density(specular: f32) -> f32 {
    return select(-1.0, (floor(-specular * 0.5) - 1.0) / 6.0, specular <= -2.0);
}

struct CrownSample {
    blade: vec4<f32>,
    coverage: f32,
    recess: f32,
    // Tangent axes of the dominant projection plane, for blade slopes.
    axes: mat2x3<f32>,
};

fn crown_weights(normal: vec3<f32>) -> vec3<f32> {
    let valid = dot(normal, normal) > 0.25;
    let n = select(CROWN_N1, normalize(normal), valid);
    let a = abs(vec3<f32>(dot(n, CROWN_N1), dot(n, CROWN_N2), dot(n, CROWN_N3)));
    let sharp = a * a * a * a;
    var w = sharp / max(sharp.x + sharp.y + sharp.z, 1e-4);
    // Skip planes that barely contribute: most pixels read one or two.
    w = select(vec3<f32>(0.0), w, w > vec3<f32>(0.12));
    return w / max(w.x + w.y + w.z, 1e-4);
}

fn crown_blade(atlas: texture_2d_array<f32>, atlas_sampler: sampler, q: vec3<f32>,
    w: vec3<f32>, tile_m: f32, layer: i32, mip: f32, shift: vec2<f32>) -> vec4<f32> {
    var acc = vec4<f32>(0.0);
    if w.x > 0.0 {
        let uv = vec2<f32>(dot(q, CROWN_N2), dot(q, CROWN_N3)) / tile_m + shift;
        acc += w.x * textureSampleLevel(atlas, atlas_sampler, uv, layer, mip);
    }
    if w.y > 0.0 {
        let uv = vec2<f32>(dot(q, CROWN_N1), dot(q, CROWN_N3)) / tile_m + shift.yx;
        acc += w.y * textureSampleLevel(atlas, atlas_sampler, uv, layer, mip);
    }
    if w.z > 0.0 {
        let uv = vec2<f32>(dot(q, CROWN_N1), dot(q, CROWN_N2)) / tile_m + shift * vec2<f32>(-1.0, 1.0);
        acc += w.z * textureSampleLevel(atlas, atlas_sampler, uv, layer, mip);
    }
    return acc;
}

// `view` points from the eye into the crown (the shadow pass passes the inward
// normal). Layers behind the shell are read where that ray meets a plane parallel
// to the surface, so leaves at different depths slide against each other as the
// camera moves: parallax inside the bush, not a texture painted on the shell.
fn foliage_crown(atlas: texture_2d_array<f32>, atlas_sampler: sampler,
    p: vec3<f32>, normal: vec3<f32>, view: vec3<f32>,
    species: i32, footprint: f32, density: f32) -> CrownSample {
    var tile_m = 1.40;
    switch species {
        case 1: { tile_m = 1.02; }
        case 2: { tile_m = 1.15; }
        case 3: { tile_m = 1.54; }
        default: {}
    }
    tile_m *= select(1.0, 0.71, density >= 0.0);
    let w = crown_weights(normal);
    let mip = log2(max(footprint * 64.0 / tile_m, 1.0));
    let layer = species * 2 + 1;
    var blade = crown_blade(atlas, atlas_sampler, p, w, tile_m, layer, mip, vec2<f32>(0.0));
    let front_coverage = blade.a;
    var coverage = front_coverage;
    var recess = 0.0;
    let inner_weight = smoothstep(0.08, 0.72, density) * (1.0 - smoothstep(0.045, 0.13, footprint));
    if coverage < 0.65 && inner_weight > 0.0 {
        let gate = 1.0 - smoothstep(0.42, 0.65, front_coverage);
        let surface_n = normalize(select(CROWN_N1, normal, dot(normal, normal) > 0.25));
        let ray = select(-surface_n, normalize(view), dot(view, view) > 0.25);
        let cos_in = clamp(abs(dot(ray, surface_n)), 0.2, 1.0);
        for (var k = 0; k < 3; k += 1) {
            let depth = tile_m * (0.14 + 0.19 * f32(k));
            let q = p + ray * (depth / cos_in);
            let shift = vec2<f32>(0.387, 0.639) * f32(k + 1);
            let inner = crown_blade(atlas, atlas_sampler, q, w, tile_m, layer,
                mip + 0.30 + 0.12 * f32(k), shift);
            let contribution = (1.0 - coverage) * inner.a * inner_weight * gate;
            let blend = contribution / max(coverage + contribution, 0.001);
            blade = mix(blade, inner, blend);
            recess = min(recess + blend * (0.36 + 0.14 * f32(k)), 0.78);
            coverage += contribution;
        }
    }
    let backing = 0.43 * smoothstep(0.58, 1.0, density);
    coverage += (1.0 - coverage) * backing;
    var axes = mat2x3<f32>(CROWN_N1, CROWN_N2);
    if w.x >= w.y && w.x >= w.z {
        axes = mat2x3<f32>(CROWN_N2, CROWN_N3);
    } else if w.y >= w.z {
        axes = mat2x3<f32>(CROWN_N1, CROWN_N3);
    }
    // A crown face hides culled interior leaves, so a hole there shows sky.
    // Once holes go subpixel they shimmer as single white points; dense
    // crowns close them before the inner layer fades, sparse ones keep gaps.
    let sealed = max(smoothstep(0.045, 0.14, footprint),
        smoothstep(0.08, 0.72, density) * smoothstep(0.018, 0.05, footprint));
    return CrownSample(blade, mix(coverage, 1.0, sealed),
        max(recess, (1.0 - blade.a) * backing), axes);
}
