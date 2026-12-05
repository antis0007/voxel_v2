// A dispersed spectral band shared by the chart surface and the globe.
// x is resolved slope, y the subpixel slope variance, z crest compression.
fn water_spectral_band(along: f32, phase_footprint: f32, wavelength: f32,
    amplitude: f32, time: f32, modulation: f32,
) -> vec3<f32> {
    let k = 6.2831853 / wavelength;
    let resolved = 1.0 - smoothstep(0.76, 2.35, k * phase_footprint);
    let variance = 0.5 * amplitude * amplitude * (1.0 - resolved * resolved);
    if resolved <= 0.0 { return vec3<f32>(0.0, variance, 0.0); }
    let phase = k * along - sqrt(9.81 * k) * time + modulation;
    let crest = cos(phase);
    return vec3<f32>(sin(phase) * amplitude * resolved / (1.0 - 0.16 * crest),
        variance, crest * resolved);
}
