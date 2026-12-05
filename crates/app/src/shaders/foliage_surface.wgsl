// Crowns use one packed blade sample, plus a recessed slice in close gaps.
// Authored solid blades also retain the painted pigment from the atlas.
@group(3) @binding(8) var foliage_atlas: texture_2d_array<f32>;
@group(3) @binding(9) var foliage_sampler: sampler;

struct FoliageSurface {
    pigment: vec3<f32>,
    normal: vec3<f32>,
    coverage: f32,
    thinness: f32,
    exposed: f32,
    blade_up: f32,
};

fn foliage_axes(direction: vec3<f32>) -> mat2x3<f32> {
    let a = abs(direction);
    if a.x > a.y && a.x > a.z {
        return mat2x3<f32>(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(0.0, 1.0, 0.0));
    }
    if a.z > a.y {
        return mat2x3<f32>(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0));
    }
    return mat2x3<f32>(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 0.0, 1.0));
}

fn foliage_surface(p: vec3<f32>, normal: vec3<f32>, view: vec3<f32>, species: i32, climate: vec2<f32>,
    footprint: f32, solid_blade: bool, crown_density: f32) -> FoliageSurface {
    let detail = 1.0 - smoothstep(select(0.08, 0.12, solid_blade), select(0.26, 0.48, solid_blade), footprint);
    if detail <= 0.0 {
        return FoliageSurface(vec3<f32>(1.0), normal, 1.0, 0.3, 1.0,
            select(0.38 + max(normal.y, 0.0) * 0.30, normal.y, solid_blade));
    }
    let tropical = smoothstep(0.53, 0.65, climate.x) * smoothstep(0.60, 0.75, climate.y);
    var tile_m = mix(1.40, 1.85, tropical);
    switch species {
        case 1: { tile_m = mix(1.02, 1.34, tropical); }
        case 2: { tile_m = 1.15; }
        case 3: { tile_m = 1.54; }
        case 4: { tile_m = mix(1.65, 2.2, tropical); }
        default: {}
    }
    let axes = foliage_axes(normal);
    var blade: vec4<f32>;
    var gradient_axes = axes;
    var recess = 0.0;
    var coverage = 1.0;
    var pigment = vec3<f32>(1.0);
    if !solid_blade {
        let crown = foliage_crown(foliage_atlas, foliage_sampler, p, normal, view, species, footprint, crown_density);
        blade = crown.blade;
        coverage = crown.coverage;
        recess = crown.recess;
        gradient_axes = crown.axes;
        // The packed thinness channel is derived from painted brightness and
        // edge relief. Remove the relief contribution to recover the pigment
        // value without a separate texture read. Species and biome supply hue.
        let slope = blade.rg * 2.0 - 1.0;
        let relief = max(abs(slope.x), abs(slope.y)) + 0.33 * min(abs(slope.x), abs(slope.y));
        let brightness = clamp((blade.b - 0.34 - 0.24 * relief) * (1.0 / 0.26), 0.0, 1.0);
        let value = mix(0.40, 0.29 + 0.73 * brightness, blade.a);
        pigment = vec3<f32>(value * mix(1.65, 1.02, recess));
    } else {
        let uv = (transpose(axes) * p) / tile_m;
        let lod = log2(max(footprint * 64.0 / tile_m, 1.0));
        blade = textureSampleLevel(foliage_atlas, foliage_sampler, uv, species * 2 + 1, lod);
        let color = textureSampleLevel(foliage_atlas, foliage_sampler, uv, species * 2, lod).rgb;
        pigment = mix(vec3<f32>(dot(color, vec3<f32>(0.2126, 0.7152, 0.0722))), color, 0.22) * 1.65;
    }
    let slope = (blade.rg * 2.0 - vec2<f32>(1.0)) * (0.72 * detail);
    let gradient = gradient_axes * slope;
    let leaf_normal = normalize(normal + gradient - normal * dot(normal, gradient));
    let thinness = blade.b * (1.0 - 0.28 * recess);
    // Snow settles on the painted blades. The shell's polygon normal changes
    // at every voxel step, even where the same blade crosses that edge.
    let crown_up = clamp(0.22 + max(normal.y, 0.0) * 0.44 + gradient.y * 0.45
        + (blade.b - 0.5) * 0.20, 0.0, 1.0);
    let exposure = select(smoothstep(0.32, 0.76, blade.a), 1.0, solid_blade);
    return FoliageSurface(mix(vec3<f32>(1.0), pigment, detail),
        leaf_normal, coverage, mix(0.3, thinness, detail),
        mix(1.0, exposure * (1.0 - recess), detail),
        select(crown_up, mix(normal.y, leaf_normal.y, 0.64), solid_blade));
}

struct FoliageAppearance {
    tint: vec4<f32>,
    snow: vec4<f32>,
    roughening: f32,
    transmission: f32,
    emission: vec3<f32>,
};

fn paint_foliage(base: vec3<f32>, appearance: FoliageAppearance) -> vec3<f32> {
    let value = dot(base, vec3<f32>(0.2126, 0.7152, 0.0722));
    let tinted = mix(base, value * appearance.tint.rgb, appearance.tint.a);
    return mix(tinted, appearance.snow.rgb, appearance.snow.a);
}

fn foliage_field(p: vec3<f32>, frequency: f32, footprint: f32) -> f32 {
    let resolved = surface_detail_weight(footprint * frequency);
    if resolved <= 0.0 { return 0.5; }
    return mix(0.5, mood_noise3(p * frequency), resolved);
}

fn foliage_lesions(p: vec3<f32>, footprint: f32) -> vec2<f32> {
    let cells = p * 7.0 + vec3<f32>(24.3, -9.7, 36.4);
    let cell = floor(cells);
    let seed = mood_hash31(cell);
    let centre = 0.36 + 0.28 * fract(seed * vec3<f32>(37.3, 73.7, 91.9));
    let radius = mix(0.23, 0.34, seed);
    let radial = length(fract(cells) - centre) / radius;
    let host = foliage_field(p + vec3<f32>(-12.2, 4.8, 3.7), 1.4, footprint);
    let present = smoothstep(0.36, 0.66, host + 0.22 * seed) * surface_detail_weight(footprint * 11.0);
    return (1.0 - smoothstep(vec2<f32>(0.72, 0.20), vec2<f32>(1.0, 0.60), vec2<f32>(radial))) * present;
}

fn foliage_appearance(p: vec3<f32>, up: f32, climate: vec2<f32>,
    footprint: f32, species: i32, exposed: f32, sky: f32, density: f32) -> FoliageAppearance {
    let preview = light.effects.z;
    let season_word = light.effects.w;
    let temperate = smoothstep(0.18, 0.34, climate.x) * (1.0 - smoothstep(0.55, 0.70, climate.x));
    let cold = 1.0 - smoothstep(0.18, 0.30, climate.x);
    let outdoors = select(1.0, 0.0, realm_rig_on());
    let deciduous = species == 0 || species == 1;
    var autumn = f32(season_word & 255u) / 255.0 * temperate * outdoors;
    var frost = cold * outdoors * mix(0.22, 0.93, f32((season_word >> 8u) & 255u) / 255.0)
        * mix(0.52, 1.0, smoothstep(0.30, 0.68, climate.y));
    if preview != 0u {
        autumn = select(0.0, 1.0, preview == 3u);
        frost = select(0.0, 1.0, preview == 2u);
    }
    autumn *= f32(deciduous);
    frost *= smoothstep(0.12, 0.83, up) * mix(0.12, 1.0, exposed) * smoothstep(0.16, 0.80, sky);
    let diseased = preview == 4u;
    let blighted = preview == 5u || preview == 6u;
    if autumn < 0.01 && frost < 0.01 && !diseased && !blighted {
        return FoliageAppearance(vec4<f32>(0.0), vec4<f32>(0.0), 0.0, 1.0, vec3<f32>(0.0));
    }

    var tint = vec4<f32>(0.0);
    var powder = vec4<f32>(0.0);
    var roughening = 0.0;
    var transmission = 1.0;
    var emission = vec3<f32>(0.0);
    if autumn >= 0.01 {
        // Whole clusters turn first, with smaller gold leaves in the transition.
        let clump = foliage_field(p + vec3<f32>(8.6, 16.3, -27.2), 1.38, footprint);
        let blade = foliage_field(p + vec3<f32>(-3.4, 11.9, 19.2), 5.6, footprint);
        let turnover = 0.74 * clump + 0.26 * blade;
        let turned = autumn * mix(0.10, 0.98, smoothstep(0.30, 0.65, turnover));
        let gold = vec3<f32>(1.95, 1.20, 0.42);
        let russet = vec3<f32>(1.78, 0.73, 0.36);
        let amber = mix(russet, gold, smoothstep(0.34, 0.66, blade) * exposed);
        tint = vec4<f32>(amber, turned);
        roughening = 0.42 * turned;
        transmission = 1.0 - 0.36 * turned;
    }
    if frost >= 0.01 {
        let cap = foliage_field(p + vec3<f32>(32.6, -2.1, 8.1), 2.4, footprint);
        let powder_grain = foliage_field(p + vec3<f32>(9.1, 2.6, 14.8), 12.5, footprint);
        let snow = frost * smoothstep(0.27, 0.64, 0.82 * cap + 0.18 * powder_grain);
        let ice = vec3<f32>(0.58, 0.70, 0.76) * mix(0.72, 1.0, powder_grain);
        powder = vec4<f32>(ice, snow);
        roughening = max(roughening, snow);
        transmission *= 1.0 - 0.78 * snow;
    }
    if diseased {
        // Jittered spots stay round in three dimensions and have dry centres.
        let spots = foliage_lesions(p, footprint);
        let lesion = spots.x;
        let bruised = vec3<f32>(0.74, 0.58, 0.34);
        let dry = vec3<f32>(1.36, 1.00, 0.48);
        let wound = mix(bruised, dry, spots.y);
        let discoloration = mix(0.13, 1.0, lesion);
        tint = vec4<f32>(mix(vec3<f32>(1.0), wound, lesion / discoloration), discoloration);
        roughening = lesion * 0.85;
        transmission = 1.0 - 0.66 * lesion;
    }
    if blighted {
        let enchanted = preview == 6u;
        let site = foliage_field(p + vec3<f32>(-27.4, 15.6, 6.2), 1.85, footprint);
        let edge = foliage_field(p + vec3<f32>(3.8, -11.6, -21.1), 6.8, footprint);
        var stain = smoothstep(0.42, 0.69, site * 0.68 + edge * 0.32 + max(density, 0.0) * 0.15);
        if enchanted {
            let branch = foliage_field(p + vec3<f32>(22.6, 4.4, 40.8), 3.1, footprint);
            let channels = abs(branch - site);
            let veins = (1.0 - smoothstep(0.016, 0.072, channels)) * smoothstep(0.43, 0.68, branch)
                * exposed * surface_detail_weight(footprint * 13.0);
            stain = smoothstep(0.44, 0.74, branch * 0.71 + edge * 0.29) * 0.69 + veins * 0.31;
            emission = vec3<f32>(0.085, 0.025, 0.16) * veins * 0.35;
        }
        let stained = select(vec3<f32>(0.72, 0.71, 0.59), vec3<f32>(0.55, 0.34, 0.78), enchanted);
        tint = vec4<f32>(stained, stain * 0.92);
        roughening = 0.55 * stain;
        transmission = 1.0 - 0.61 * stain;
    }
    return FoliageAppearance(tint, powder, roughening, transmission, emission);
}

// The canopy has its own path so leaves skip masonry grain and terrain noise.
fn foliage_color(base: vec3<f32>, p: vec3<f32>, normal: vec3<f32>, block: u32,
    footprint: f32, climate: vec2<f32>) -> vec3<f32> {
    let landscape_p = p.xz * cam.world_params.x;
    let metric_footprint = footprint * cam.world_params.x;
    if block == BLOCK_PALM_LEAVES {
        // The mesh carries the raised midrib and blade-edge colour. Use a
        // continuous waxy finish and let the folded normals shape the light.
        let underside = vec3<f32>(0.89, 1.01, 0.92);
        let upper = vec3<f32>(1.12, 1.08, 0.64);
        let face_tint = mix(underside, upper, smoothstep(-0.65, 0.70, normal.y));
        let pigment = surface_noise_filtered((landscape_p + vec2<f32>(p.y * cam.world_params.x * 0.3)) * 0.53,
            metric_footprint * 0.53);
        return base * face_tint * mix(0.91, 1.09, pigment);
    }
    // Three painted tones per crown lobe, chosen by face orientation:
    // sunlit tops lean yellow-green, sides keep the mid green and
    // undersides take the cool sky bounce instead of sinking to dark
    // green. Every term is a smooth metric field, so the tone survives
    // when the detail filters away and no motif repeats per voxel.
    // Species is geometry metadata, not a side effect of its palette.
    // Only legacy proxies without a block key retain the colour fallback.
    let pine = select(select(0.0, 1.0, block == BLOCK_PINE_LEAVES),
        smoothstep(-0.02, 0.02, base.b - base.r), block == 0u);
    let luma = dot(base, vec3<f32>(0.2126, 0.7152, 0.0722));
    let grove = surface_noise_filtered(landscape_p / 34.0 + vec2<f32>(8.0, 61.0), metric_footprint / 34.0);
    let crown_uv = (p.xz + p.y * vec2<f32>(0.41, -0.23)) * cam.world_params.x;
    // The blade atlas supplies fine breakup. One broader field shades crown lobes.
    let crown_mass = surface_noise_filtered(crown_uv / 4.8, metric_footprint * 0.27);
    // Neighbouring groves drift between warm and cool greens.
    var mid = mix(base, vec3<f32>(luma), 0.16)
        * mix(vec3<f32>(0.80, 0.86, 0.80), vec3<f32>(0.90, 0.90, 0.70), grove);
    var tropical = 0.0;
    var needle_tint = vec3<f32>(1.0);
    if cam.scene_seed.y >= 10u {
        // Crowns follow the climate their floor does: savanna khaki,
        // rainforest deep emerald, cold stands grey-green.
        let warm = smoothstep(0.53, 0.60, climate.x);
        let polar = 1.0 - smoothstep(0.21, 0.30, climate.x);
        let temperate = (1.0 - warm) * (1.0 - polar);
        let savanna = warm * (1.0 - smoothstep(0.46, 0.53, climate.y));
        let woodland = temperate * smoothstep(0.52, 0.58, climate.y);
        let heath = temperate * (1.0 - smoothstep(0.42, 0.47, climate.x))
            * (1.0 - smoothstep(0.55, 0.61, climate.y));
        let height = p.y * cam.world_params.x;
        let fen = smoothstep(0.75, 0.81, climate.y) * smoothstep(15.5, 17.5, height)
            * (1.0 - smoothstep(38.0, 44.0, height));
        let taiga = polar * smoothstep(0.39, 0.46, climate.y);
        tropical = warm * smoothstep(0.65, 0.72, climate.y) * (1.0 - pine);
        mid = mix(mid, vec3<f32>(luma) * vec3<f32>(0.78, 1.04, 0.70), woodland * 0.24);
        mid = mix(mid, vec3<f32>(luma) * vec3<f32>(0.94, 1.02, 0.80), heath * 0.30);
        mid = mix(mid, vec3<f32>(luma) * vec3<f32>(0.64, 0.98, 0.72), fen * 0.34);
        mid = mix(mid, vec3<f32>(luma) * vec3<f32>(1.30, 1.16, 0.54), savanna * 0.60 * (1.0 - pine));
        mid = mix(mid, vec3<f32>(luma) * vec3<f32>(0.54, 1.14, 0.68), tropical * 0.68);
        mid = mix(mid, vec3<f32>(luma) * vec3<f32>(0.84, 0.98, 0.86), polar * 0.40);
        needle_tint = mix(needle_tint, vec3<f32>(0.86, 0.97, 1.05), taiga);
    }
    var lobe_top = mid * vec3<f32>(1.62, 1.46, 0.56);
    var lobe_under = mix(mid, vec3<f32>(luma) * vec3<f32>(0.80, 0.98, 1.18), 0.66);
    var lobe_side = mid * (0.80 + crown_mass * 0.34);
    // A painted three-tone ramp follows crown lobes in world space. The
    // filtered mass blends out before individual lobe bands become pixels.
    let band_weight = tropical * surface_detail_weight(metric_footprint / 2.2);
    let emerald = smoothstep(0.33, 0.42, crown_mass);
    let lime = smoothstep(0.62, 0.71, crown_mass);
    let crown_top = vec3<f32>(0.48, 0.94, 0.69)
        + emerald * vec3<f32>(0.26, 0.27, -0.10) + lime * vec3<f32>(0.45, 0.22, -0.18);
    let crown_side = mix(vec3<f32>(0.32, 0.70, 0.55), vec3<f32>(0.55, 0.98, 0.61), emerald);
    lobe_top = mix(lobe_top, luma * crown_top, band_weight);
    lobe_side = mix(lobe_side, luma * crown_side, band_weight);
    lobe_under = mix(lobe_under, luma * vec3<f32>(0.36, 0.67, 0.64), tropical * 0.73);
    // Rare autumn-gold stands: one regional field, soft at its edges.
    let gold = smoothstep(0.85, 0.91, surface_noise_filtered(landscape_p / 260.0
        + vec2<f32>(23.0, -57.0), metric_footprint / 260.0)) * (1.0 - pine);
    lobe_top = mix(lobe_top, vec3<f32>(luma) * vec3<f32>(2.30, 1.62, 0.42), gold);
    lobe_side = mix(lobe_side, vec3<f32>(luma) * vec3<f32>(1.86, 1.10, 0.30) * (0.80 + crown_mass * 0.34), gold);
    lobe_under = mix(lobe_under, vec3<f32>(luma) * vec3<f32>(1.10, 0.86, 0.80), gold);
    // Broadleaf middle planes retain pigment in shade; the sunlit tops
    // and darker conifers keep their existing range. This is reflectance,
    // still gated by the actual sky, canopy and local light below.
    lobe_side *= 1.12;
    lobe_under *= 1.12;
    let up = smoothstep(0.30, 0.90, normal.y);
    let down = smoothstep(0.30, 0.90, -normal.y);
    // Lobe tops also carry the mass shading, so the sunlit plane of a
    // crown is a field of lighter and darker clumps rather than flat.
    let broadleaf = mix(mix(lobe_side, lobe_top * (0.88 + crown_mass * 0.20), up), lobe_under, down);
    // Conifers stay dark value anchors with a narrower tonal range, but
    // the same clump field keeps a tall flame from reading as one slab.
    let needles = base * needle_tint * mix(0.86, 1.02, grove) * (0.90 + crown_mass * 0.20)
        * mix(vec3<f32>(1.0), vec3<f32>(1.16, 1.12, 0.84), up * 0.6)
        * mix(vec3<f32>(1.0), vec3<f32>(0.92, 1.0, 1.14), down * 0.6);
    return max(mix(broadleaf, needles, pine), vec3<f32>(0.002));
}
