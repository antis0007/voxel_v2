//! Occupancy of one 32-cubed chunk as a two-level bit tree, built for ray
//! traversal instead of triangles.
//!
//! The chunk is an 8x8x8 grid of bricks, each 4x4x4 voxels. Two 512-bit masks
//! say which bricks hold any solid voxel and which are completely solid; a
//! brick that is neither stores one `u64`, a bit per voxel. A brick's word is
//! found by counting the mixed bricks before it (`popcount`), so the tree holds
//! no pointers and a flat ground chunk is about a kilobyte.
//!
//! `raycast` walks the brick grid, skips empty bricks in one step and descends
//! into a mixed brick's 64 bits. Nothing draws from this yet; it is the data
//! structure and its exactness tests.
use glam::{IVec3, Vec3};

/// Voxels along a chunk edge.
pub const SIZE: i32 = 32;
/// Voxels along a brick edge.
pub const BRICK: i32 = 4;
/// Bricks along a chunk edge.
pub const BRICKS: i32 = SIZE / BRICK;
const MASK_WORDS: usize = (BRICKS * BRICKS * BRICKS) as usize / 64;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RayTree {
    /// Bricks with at least one solid voxel.
    any: [u64; MASK_WORDS],
    /// Bricks with every voxel solid; they store no word.
    full: [u64; MASK_WORDS],
    /// One occupancy word per mixed brick, in brick-index order.
    mixed: Vec<u64>,
}

/// First solid voxel a ray meets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    /// Chunk-local voxel.
    pub cell: IVec3,
    /// Distance along the ray, in voxels.
    pub t: f32,
    /// Outward normal of the face the ray entered through; zero when the ray
    /// starts inside a solid voxel.
    pub normal: IVec3,
}

fn brick_index(brick: IVec3) -> usize {
    ((brick.y * BRICKS + brick.z) * BRICKS + brick.x) as usize
}

fn voxel_bit(local: IVec3) -> u64 {
    1u64 << ((local.y * BRICK + local.z) * BRICK + local.x)
}

fn bit(mask: &[u64; MASK_WORDS], index: usize) -> bool {
    mask[index / 64] >> (index % 64) & 1 == 1
}

impl RayTree {
    /// Builds the tree from `solid(x, y, z)` over the chunk's 32-cubed voxels.
    pub fn build(mut solid: impl FnMut(IVec3) -> bool) -> Self {
        let mut tree = Self::default();
        for by in 0..BRICKS {
            for bz in 0..BRICKS {
                for bx in 0..BRICKS {
                    let brick = IVec3::new(bx, by, bz);
                    let mut word = 0u64;
                    for y in 0..BRICK {
                        for z in 0..BRICK {
                            for x in 0..BRICK {
                                let local = IVec3::new(x, y, z);
                                if solid(brick * BRICK + local) {
                                    word |= voxel_bit(local);
                                }
                            }
                        }
                    }
                    if word == 0 {
                        continue;
                    }
                    let index = brick_index(brick);
                    tree.any[index / 64] |= 1 << (index % 64);
                    if word == u64::MAX {
                        tree.full[index / 64] |= 1 << (index % 64);
                    } else {
                        tree.mixed.push(word);
                    }
                }
            }
        }
        tree
    }

    /// Occupancy word of a brick: all zeros, all ones, or its stored bits.
    fn brick_word(&self, brick: IVec3) -> u64 {
        let index = brick_index(brick);
        if !bit(&self.any, index) {
            return 0;
        }
        if bit(&self.full, index) {
            return u64::MAX;
        }
        // Rank: mixed bricks before this one.
        let mut before = 0u32;
        for word in 0..=index / 64 {
            let mut mixed = self.any[word] & !self.full[word];
            if word == index / 64 {
                mixed &= (1u64 << (index % 64)) - 1;
            }
            before += mixed.count_ones();
        }
        self.mixed.get(before as usize).copied().unwrap_or(0)
    }

    /// Whether chunk-local voxel `p` is solid; outside the chunk is empty.
    pub fn get(&self, p: IVec3) -> bool {
        if p.cmplt(IVec3::ZERO).any() || p.cmpge(IVec3::splat(SIZE)).any() {
            return false;
        }
        self.brick_word(p / BRICK) & voxel_bit(p % BRICK) != 0
    }

    /// Bytes this tree occupies: both masks and the mixed words.
    pub fn bytes(&self) -> usize {
        2 * MASK_WORDS * 8 + self.mixed.len() * 8
    }

    /// The tree as 32-bit words for a GPU buffer, read by `shaders/ray_tree.wgsl`
    /// in the app crate: `any` (16 words, low half first), `full` (16), the
    /// number of mixed bricks before each 64-brick group (8), then two words
    /// per mixed brick. Change the layout there and here in the same patch.
    pub fn gpu_words(&self) -> Vec<u32> {
        let halves = |word: &u64| [*word as u32, (*word >> 32) as u32];
        let mut words = Vec::with_capacity(5 * MASK_WORDS + 2 * self.mixed.len());
        words.extend(self.any.iter().flat_map(halves));
        words.extend(self.full.iter().flat_map(halves));
        let mut before = 0u32;
        for group in 0..MASK_WORDS {
            words.push(before);
            before += (self.any[group] & !self.full[group]).count_ones();
        }
        words.extend(self.mixed.iter().flat_map(halves));
        words
    }

    /// The mixed bricks' occupancy words, for sharing identical bricks across chunks.
    pub fn mixed_words(&self) -> &[u64] {
        &self.mixed
    }

    /// First solid voxel along `origin + t * dir` for `t` in `0..=max_t`.
    /// `origin` is in chunk-local voxels and `dir` need not be unit length
    /// (`t` is then in units of its length).
    pub fn raycast(&self, origin: Vec3, dir: Vec3, max_t: f32) -> Option<Hit> {
        let (enter, exit, face) = slab(origin, dir, Vec3::ZERO, Vec3::splat(SIZE as f32))?;
        let end = exit.min(max_t);
        let mut hit = None;
        walk(origin, dir, IVec3::ZERO, BRICK, BRICKS, enter.max(0.0), end, face, |brick, t, face| {
            let word = self.brick_word(brick);
            if word == 0 {
                return false;
            }
            let base = brick * BRICK;
            let brick_end = slab(origin, dir, base.as_vec3(), (base + BRICK).as_vec3()).map_or(t, |s| s.1).min(end);
            walk(origin, dir, base, 1, BRICK, t, brick_end, face, |cell, t, face| {
                if word & voxel_bit(cell - base) == 0 {
                    return false;
                }
                hit = Some(Hit { cell, t, normal: face });
                true
            })
        });
        hit
    }
}

/// Entry and exit distance of a ray through the box `lo..hi`, with the outward
/// normal of the entry face (zero when the ray starts inside).
fn slab(origin: Vec3, dir: Vec3, lo: Vec3, hi: Vec3) -> Option<(f32, f32, IVec3)> {
    let (mut enter, mut exit, mut face) = (f32::NEG_INFINITY, f32::INFINITY, IVec3::ZERO);
    for axis in 0..3 {
        let (o, d) = (origin[axis], dir[axis]);
        if d == 0.0 {
            if o < lo[axis] || o >= hi[axis] {
                return None;
            }
            continue;
        }
        let (a, b) = ((lo[axis] - o) / d, (hi[axis] - o) / d);
        let (near, far) = if a < b { (a, b) } else { (b, a) };
        if near > enter {
            enter = near;
            face = IVec3::ZERO;
            face[axis] = if d > 0.0 { -1 } else { 1 };
        }
        exit = exit.min(far);
    }
    if enter > exit || exit < 0.0 {
        return None;
    }
    if enter < 0.0 {
        face = IVec3::ZERO;
    }
    Some((enter, exit, face))
}

/// Grid walk (Amanatides and Woo) over cells of `cell` voxels in the block of
/// `count` cells per axis starting at voxel `base`. Calls `visit(cell origin
/// index, entry distance, entry face normal)` in order from `start` until it
/// returns true, the ray leaves the block or passes `end`.
#[allow(clippy::too_many_arguments)]
fn walk(
    origin: Vec3,
    dir: Vec3,
    base: IVec3,
    cell: i32,
    count: i32,
    start: f32,
    end: f32,
    start_face: IVec3,
    mut visit: impl FnMut(IVec3, f32, IVec3) -> bool,
) -> bool {
    let size = cell as f32;
    let at = origin + dir * start;
    let mut index = IVec3::ZERO;
    let mut step = IVec3::ZERO;
    let mut next = Vec3::splat(f32::INFINITY);
    let mut delta = Vec3::splat(f32::INFINITY);
    for axis in 0..3 {
        let local = (at[axis] - base[axis] as f32) / size;
        index[axis] = (local.floor() as i32).clamp(0, count - 1);
        let d = dir[axis];
        if d != 0.0 {
            step[axis] = if d > 0.0 { 1 } else { -1 };
            let edge = base[axis] as f32 + (index[axis] + i32::from(d > 0.0)) as f32 * size;
            next[axis] = (edge - origin[axis]) / d;
            delta[axis] = size / d.abs();
        }
    }
    let (mut t, mut face) = (start, start_face);
    loop {
        let found = if cell == 1 { base + index } else { index };
        if visit(found, t, face) {
            return true;
        }
        let axis = if next.x <= next.y && next.x <= next.z { 0 } else if next.y <= next.z { 1 } else { 2 };
        t = next[axis];
        if t > end || !t.is_finite() {
            return false;
        }
        index[axis] += step[axis];
        if index[axis] < 0 || index[axis] >= count {
            return false;
        }
        next[axis] += delta[axis];
        face = IVec3::ZERO;
        face[axis] = -step[axis];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash(p: IVec3, seed: u32) -> u32 {
        let mut h = seed ^ (p.x as u32).wrapping_mul(0x9e37_79b1) ^ (p.y as u32).wrapping_mul(0x85eb_ca77)
            ^ (p.z as u32).wrapping_mul(0xc2b2_ae3d);
        h ^= h >> 15;
        h = h.wrapping_mul(0x2c1b_3c6d);
        h ^ h >> 13
    }

    /// Rolling ground with scattered floating voxels and a solid slab.
    fn terrain(seed: u32) -> impl Fn(IVec3) -> bool {
        move |p| {
            let ground = 10 + (hash(IVec3::new(p.x / 5, 0, p.z / 5), seed) % 9) as i32;
            p.y < ground || (p.y > 24 && hash(p, seed) % 23 == 0) || (p.y < 4)
        }
    }

    /// One-voxel steps, every voxel tested: the reference the tree must match.
    fn brute(solid: &impl Fn(IVec3) -> bool, origin: Vec3, dir: Vec3, max_t: f32) -> Option<Hit> {
        let (enter, exit, face) = slab(origin, dir, Vec3::ZERO, Vec3::splat(SIZE as f32))?;
        let mut hit = None;
        walk(origin, dir, IVec3::ZERO, 1, SIZE, enter.max(0.0), exit.min(max_t), face, |cell, t, normal| {
            if !solid(cell) {
                return false;
            }
            hit = Some(Hit { cell, t, normal });
            true
        });
        hit
    }

    #[test]
    fn tree_reproduces_every_voxel() {
        for seed in 0..4 {
            let solid = terrain(seed);
            let tree = RayTree::build(&solid);
            for y in 0..SIZE {
                for z in 0..SIZE {
                    for x in 0..SIZE {
                        let p = IVec3::new(x, y, z);
                        assert_eq!(tree.get(p), solid(p), "voxel {p} seed {seed}");
                    }
                }
            }
            assert!(!tree.get(IVec3::new(-1, 0, 0)) && !tree.get(IVec3::new(0, SIZE, 0)));
        }
        assert_eq!(RayTree::build(|_| false).bytes(), 2 * MASK_WORDS * 8);
        assert_eq!(RayTree::build(|_| true).bytes(), 2 * MASK_WORDS * 8);
    }

    #[test]
    fn rays_hit_the_same_voxel_as_one_voxel_stepping() {
        let mut hits = 0;
        for seed in 0..3 {
            let solid = terrain(seed);
            let tree = RayTree::build(&solid);
            for n in 0..4000u32 {
                let r = |k: u32| hash(IVec3::new(n as i32, k as i32, seed as i32), 77) as f32 / u32::MAX as f32;
                // Origins inside and outside the chunk, any direction.
                let origin = Vec3::new(r(0), r(1), r(2)) * 48.0 - Vec3::splat(8.0);
                let dir = (Vec3::new(r(3), r(4), r(5)) - Vec3::splat(0.5)).normalize_or_zero();
                if dir == Vec3::ZERO {
                    continue;
                }
                let (fast, slow) = (tree.raycast(origin, dir, 200.0), brute(&solid, origin, dir, 200.0));
                match (fast, slow) {
                    (Some(a), Some(b)) => {
                        hits += 1;
                        // Brick and voxel walks may enter a shared corner in a
                        // different order; the distance must still agree.
                        assert!((a.t - b.t).abs() < 1e-3, "ray {n} seed {seed}: {a:?} vs {b:?}");
                        assert!(solid(a.cell), "ray {n} seed {seed} reports an empty voxel");
                    }
                    (None, None) => {}
                    other => panic!("ray {n} seed {seed}: {other:?}"),
                }
            }
        }
        assert!(hits > 2000, "the fixture must exercise real hits, got {hits}");
    }

    #[test]
    fn axis_rays_and_inside_starts() {
        let tree = RayTree::build(|p| p.y < 8);
        let down = tree.raycast(Vec3::new(5.5, 40.0, 7.5), Vec3::NEG_Y, 100.0);
        assert_eq!(down.map(|h| (h.cell, h.normal)), Some((IVec3::new(5, 7, 7), IVec3::Y)));
        assert!(down.is_some_and(|h| (h.t - 32.0).abs() < 1e-4));
        let inside = tree.raycast(Vec3::new(5.5, 3.5, 7.5), Vec3::X, 100.0);
        assert_eq!(inside.map(|h| (h.cell, h.normal, h.t)), Some((IVec3::new(5, 3, 7), IVec3::ZERO, 0.0)));
        assert_eq!(tree.raycast(Vec3::new(5.5, 20.0, 7.5), Vec3::X, 100.0), None);
        assert_eq!(tree.raycast(Vec3::new(5.5, 40.0, 7.5), Vec3::NEG_Y, 10.0), None, "max_t stops the ray");
    }
}
