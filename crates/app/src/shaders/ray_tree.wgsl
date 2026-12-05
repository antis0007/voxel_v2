// Ray traversal of a chunk's occupancy tree (engine_voxel::ray_tree). The
// includer declares `ray_tree_words: array<u32>`; a tree at word `base` is laid
// out by `RayTree::gpu_words`:
//   [0, 16)  bricks holding any solid voxel, 512 bits, low word first
//   [16, 32) bricks that are completely solid
//   [32, 40) mixed bricks before each 64-brick group
//   [40, ..) one 64-bit occupancy word per mixed brick, low half first
// Every step mirrors `RayTree::raycast`; change both in the same patch.

const RAY_TREE_SIZE: i32 = 32;
const RAY_TREE_BRICK: i32 = 4;
const RAY_TREE_BRICKS: i32 = 8;
const RAY_TREE_FAR: f32 = 3.0e38;

struct RayTreeHit {
    hit: bool,
    // Distance along the ray, in voxels.
    t: f32,
    // Chunk-local voxel.
    cell: vec3<i32>,
    // Outward normal of the entry face; zero when the ray starts inside.
    normal: vec3<i32>,
}

struct RayTreeSpan {
    ok: bool,
    enter: f32,
    exit: f32,
    face: vec3<i32>,
}

// Entry and exit distance through the box `lo..hi`.
fn ray_tree_slab(origin: vec3<f32>, dir: vec3<f32>, lo: vec3<f32>, hi: vec3<f32>) -> RayTreeSpan {
    var span = RayTreeSpan(false, -RAY_TREE_FAR, RAY_TREE_FAR, vec3<i32>(0));
    for (var axis = 0; axis < 3; axis++) {
        let o = origin[axis];
        let d = dir[axis];
        if d == 0.0 {
            if o < lo[axis] || o >= hi[axis] { return span; }
            continue;
        }
        let a = (lo[axis] - o) / d;
        let b = (hi[axis] - o) / d;
        let near = min(a, b);
        let far = max(a, b);
        if near > span.enter {
            span.enter = near;
            span.face = vec3<i32>(0);
            span.face[axis] = select(1, -1, d > 0.0);
        }
        span.exit = min(span.exit, far);
    }
    if span.enter > span.exit || span.exit < 0.0 { return span; }
    if span.enter < 0.0 { span.face = vec3<i32>(0); }
    span.ok = true;
    return span;
}

// Occupancy of one brick as (low, high) words: zeros, ones, or its stored bits.
fn ray_tree_brick(base: u32, brick: vec3<i32>) -> vec2<u32> {
    let index = u32((brick.y * RAY_TREE_BRICKS + brick.z) * RAY_TREE_BRICKS + brick.x);
    let group = index / 64u;
    let bit = index % 64u;
    let half = bit / 32u;
    let mask = 1u << (bit % 32u);
    let any = vec2<u32>(ray_tree_words[base + group * 2u], ray_tree_words[base + group * 2u + 1u]);
    if (any[half] & mask) == 0u { return vec2<u32>(0u); }
    let full = vec2<u32>(ray_tree_words[base + 16u + group * 2u], ray_tree_words[base + 17u + group * 2u]);
    if (full[half] & mask) != 0u { return vec2<u32>(0xffffffffu); }
    let mixed = any & ~full;
    // Rank: mixed bricks before this one.
    var before = ray_tree_words[base + 32u + group] + countOneBits(mixed[half] & (mask - 1u));
    if half == 1u { before += countOneBits(mixed.x); }
    let at = base + 40u + before * 2u;
    return vec2<u32>(ray_tree_words[at], ray_tree_words[at + 1u]);
}

struct RayTreeWalk {
    index: vec3<i32>,
    step: vec3<i32>,
    next: vec3<f32>,
    delta: vec3<f32>,
}

// Start of a grid walk over cells of `cell` voxels in a block of `count`
// cells per axis whose minimum corner is voxel `corner`.
fn ray_tree_walk(origin: vec3<f32>, dir: vec3<f32>, corner: vec3<i32>, cell: i32, count: i32, start: f32) -> RayTreeWalk {
    let size = f32(cell);
    let at = origin + dir * start;
    var walk = RayTreeWalk(vec3<i32>(0), vec3<i32>(0), vec3<f32>(RAY_TREE_FAR), vec3<f32>(RAY_TREE_FAR));
    for (var axis = 0; axis < 3; axis++) {
        let local = (at[axis] - f32(corner[axis])) / size;
        walk.index[axis] = clamp(i32(floor(local)), 0, count - 1);
        let d = dir[axis];
        if d != 0.0 {
            walk.step[axis] = select(-1, 1, d > 0.0);
            let edge = f32(corner[axis]) + f32(walk.index[axis] + select(0, 1, d > 0.0)) * size;
            walk.next[axis] = (edge - origin[axis]) / d;
            walk.delta[axis] = size / abs(d);
        }
    }
    return walk;
}

// Axis of the nearest cell boundary.
fn ray_tree_axis(next: vec3<f32>) -> i32 {
    if next.x <= next.y && next.x <= next.z { return 0; }
    if next.y <= next.z { return 1; }
    return 2;
}

// First solid voxel along `origin + t * dir` for t in 0..=max_t, with `origin`
// in chunk-local voxels.
fn ray_tree_cast(base: u32, origin: vec3<f32>, dir: vec3<f32>, max_t: f32) -> RayTreeHit {
    return ray_tree_cast_capped(base, origin, dir, max_t, 24);
}

// `ray_tree_cast` visiting at most `max_bricks` (clamped to 24) outer bricks;
// a capped ray that runs out of bricks reports a miss.
fn ray_tree_cast_capped(base: u32, origin: vec3<f32>, dir: vec3<f32>, max_t: f32, max_bricks: i32) -> RayTreeHit {
    let brick_limit = clamp(max_bricks, 1, 24);
    var result = RayTreeHit(false, 0.0, vec3<i32>(0), vec3<i32>(0));
    let chunk = ray_tree_slab(origin, dir, vec3<f32>(0.0), vec3<f32>(f32(RAY_TREE_SIZE)));
    if !chunk.ok { return result; }
    let end = min(chunk.exit, max_t);
    var outer = ray_tree_walk(origin, dir, vec3<i32>(0), RAY_TREE_BRICK, RAY_TREE_BRICKS, max(chunk.enter, 0.0));
    var outer_t = max(chunk.enter, 0.0);
    var outer_face = chunk.face;
    // A ray crosses at most 3 * 8 - 2 bricks.
    for (var i = 0; i < brick_limit; i++) {
        let word = ray_tree_brick(base, outer.index);
        if (word.x | word.y) != 0u {
            let corner = outer.index * RAY_TREE_BRICK;
            let brick = ray_tree_slab(origin, dir, vec3<f32>(corner), vec3<f32>(corner + RAY_TREE_BRICK));
            let brick_end = min(select(outer_t, brick.exit, brick.ok), end);
            var inner = ray_tree_walk(origin, dir, corner, 1, RAY_TREE_BRICK, outer_t);
            var inner_t = outer_t;
            var inner_face = outer_face;
            for (var j = 0; j < 12; j++) {
                let bit = u32((inner.index.y * RAY_TREE_BRICK + inner.index.z) * RAY_TREE_BRICK + inner.index.x);
                if (word[bit / 32u] & (1u << (bit % 32u))) != 0u {
                    return RayTreeHit(true, inner_t, corner + inner.index, inner_face);
                }
                let axis = ray_tree_axis(inner.next);
                inner_t = inner.next[axis];
                if inner_t > brick_end { break; }
                inner.index[axis] += inner.step[axis];
                if inner.index[axis] < 0 || inner.index[axis] >= RAY_TREE_BRICK { break; }
                inner.next[axis] += inner.delta[axis];
                inner_face = vec3<i32>(0);
                inner_face[axis] = -inner.step[axis];
            }
        }
        let axis = ray_tree_axis(outer.next);
        outer_t = outer.next[axis];
        if outer_t > end { break; }
        outer.index[axis] += outer.step[axis];
        if outer.index[axis] < 0 || outer.index[axis] >= RAY_TREE_BRICKS { break; }
        outer.next[axis] += outer.delta[axis];
        outer_face = vec3<i32>(0);
        outer_face[axis] = -outer.step[axis];
    }
    return result;
}
