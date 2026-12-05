# Moon far tone tiles (Task 6 finding)

Status: read-only trace from source. Not confirmed against the owner's screenshot or a capture.

## Path
From 3.0 SOI the moon is the body ground mesh, not the sky sprite. The mesh is built in `crates/app/src/planet/ground_mesh.rs` (patch build around L250-259, vertex output L462) and shaded by `body_ground` in `crates/app/src/shaders/world_shader.wgsl` (L736).

## Tone lookup and footprint
- Each vertex carries `surface = [uv.x, uv.y, AUTHORED_SURFACE, uv_origin]` (ground_mesh.rs L462).
- `uv` is metres from a 256 m cell corner (`UV_CELL_M = 256.0`, L41). The cell index is rounded and clamped to ±31 (L253). `uv_origin` packs the cell index into one f32 (L256).
- `body_ground` rebuilds `origin = origin_cells * 256.0` (world_shader.wgsl L747-748) and samples three noise octaves at body_q / 0.45, /2.8 and /17.3 m (L760-769).
- Each octave fades out when `footprint / scale` reaches 0.6. `footprint` is the metres of ground per pixel from `dpdx(uv)` and `dpdy(uv)` (L744, L763).

## Likely cause (not proven)
1. The clamp at ±31 cells (±7936 m) is the likely source. A patch whose centre lies beyond that range gets a clamped origin, so its `uv` is no longer small. It grows with distance from the clamp, loses f32 precision, and is not continuous with its neighbours. That would show as square, per-patch tone steps. This only applies if moon patches reach past ±7936 m from the origin. Check the moon radius, patch size and `radius` in the L253 closure.
2. From orbit every octave has faded (footprint is much larger than 17.3 m x 0.6). The tone is then about 1.0 and the colour comes from per-vertex `colors` and per-face flat shading. Square tiles would then be mesh patch or face borders, not the noise.
   - If so, the fix is smoothing vertex colours across patch seams.

## Smallest fix candidates
- For cause 1: do not clamp the cell. Pack it as two f32 or integer lanes, or take the origin modulo the largest noise period using `body_wrap`. The shader already wraps with `body_wrap` for the grain.
- For cause 2: share edge vertex colours between neighbouring patches.

## Not determined
Which of the two applies. One orbit capture with `uv` or `footprint` written out as colour would decide it. `globe_shader.wgsl` was not touched.
