//! Spatial openings supplement the six-face summary. A face is divided into
//! 8x8 tiles: rounding an opening outward can retain extra geometry, never
//! hide it. Separate air components keep separate sets of openings.
use super::*;
use std::sync::atomic::AtomicUsize;
use crate::mesh::visibility_cone::RayCone;

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct CameraVisibility {
    pub openings: FaceOpenings,
    pub rays: [RayCone; 6],
}

impl CameraVisibility {
    pub const OPEN: Self = Self { openings: [u64::MAX; 6], rays: [RayCone::OPEN; 6] };
}

pub type FaceOpenings = [u64; 6];
const MAX_COMPONENTS: usize = 32;
const PORTAL_BYTES: usize = 8 * 1024 * 1024;
static LIVE_BYTES: AtomicUsize = AtomicUsize::new(0);

struct Components(Box<[FaceOpenings]>);

impl Drop for Components {
    fn drop(&mut self) {
        LIVE_BYTES.fetch_sub(std::mem::size_of_val(&*self.0), Ordering::Relaxed);
    }
}

pub struct ChunkVisibility {
    pub links: ChunkConnectivity,
    components: Option<Components>,
}

impl ChunkVisibility {
    pub fn uniform(block: BlockId) -> Self {
        Self { links: ChunkConnectivity::uniform(block), components: None }
    }

    pub fn has_openings(&self) -> bool { self.components.is_some() }

    pub fn exits(&self, entered: &FaceOpenings) -> FaceOpenings {
        let Some(components) = &self.components else {
            let faces = entered.iter().enumerate().fold(0u8, |bits, (d, &mask)|
                bits | (u8::from(mask != 0) << d));
            let exits = self.links.exits_from(faces);
            return std::array::from_fn(|d| if exits & (1 << d) != 0 { u64::MAX } else { 0 });
        };
        let mut exits = [0; 6];
        for component in &*components.0 {
            if (0..6).any(|d| component[d] & entered[d] != 0) {
                for d in 0..6 { exits[d] |= component[d]; }
            }
        }
        exits
    }

    pub fn compute(chunk: &GeneratedChunk, cancelled: &AtomicBool) -> Option<Self> {
        let mut work = CameraFlood::default();
        let (solid, spills) = work.load(chunk)?;
        if solid == 0 || solid == N * N * N {
            let links = if solid == 0 { ChunkConnectivity::ALL_OPEN } else { ChunkConnectivity::SEALED };
            return Some(Self { links: links.with_spill(spills), components: None });
        }
        let mut links = ChunkConnectivity::SEALED;
        let mut components = Vec::new();
        for row in 0..N * N {
            while work.seen[row] != u32::MAX {
                let x = (!work.seen[row]).trailing_zeros() as usize;
                let openings = work.component(row * N + x, cancelled)?;
                let faces = openings.iter().enumerate().fold(0u8, |bits, (d, &mask)|
                    bits | (u8::from(mask != 0) << d));
                links.link_component(faces);
                if faces == 0 { continue; }
                if components.len() == MAX_COMPONENTS {
                    // Pathological perforated chunks use the older conservative
                    // summary instead of allocating unbounded portal records.
                    return ChunkConnectivity::compute(chunk, cancelled)
                        .map(|links| Self { links, components: None });
                }
                components.push(openings);
            }
        }
        if components.is_empty() || components.as_slice() == [[u64::MAX; 6]] {
            return Some(Self { links: links.with_spill(spills), components: None });
        }
        let bytes = std::mem::size_of_val(components.as_slice());
        let components = if LIVE_BYTES.fetch_update(Ordering::Relaxed, Ordering::Relaxed,
            |used| used.checked_add(bytes).filter(|&next| next <= PORTAL_BYTES)).is_ok() {
            Some(Components(components.into_boxed_slice()))
        } else { None };
        Some(Self { links: links.with_spill(spills), components })
    }
}

/// Reused for the camera component; no full terrain source is retained here.
#[derive(Default)]
pub struct CameraFlood {
    opaque: Vec<u32>,
    seen: Vec<u32>,
    stack: Vec<u16>,
    solid_cells: usize,
    // Camera only: workers computing ordinary components never allocate this.
    // One fixed 32^3 grid is 3 MiB; the queue is at most 64 KiB.
    rays: Vec<RayCone>,
}

impl CameraFlood {
    fn load(&mut self, chunk: &GeneratedChunk) -> Option<(usize, bool)> {
        if chunk.blocks.len() != (PADDED_CHUNK_SIZE as usize).pow(3) {
            self.opaque.clear();
            return None;
        }
        self.opaque.clear();
        self.opaque.resize(N * N, 0);
        let (mut solid, mut spills) = (0, false);
        for y in 0..N {
            for z in 0..N {
                let start = GeneratedChunk::local_index(CHUNK_PAD, y as i32 + CHUNK_PAD, z as i32 + CHUNK_PAD);
                let mut bits = 0u32;
                for (x, &block) in chunk.blocks[start..start + N].iter().enumerate() {
                    if occludes(block) { bits |= 1 << x; }
                    else if !spills { spills = spills_out(block); }
                }
                self.opaque[y * N + z] = bits;
                solid += bits.count_ones() as usize;
            }
        }
        self.solid_cells = solid;
        self.seen.clone_from(&self.opaque);
        Some((solid, spills))
    }

    pub(crate) fn openings(&mut self, chunk: &GeneratedChunk, local: glam::IVec3, refresh: bool) -> Option<CameraVisibility> {
        if refresh || self.opaque.len() != N * N { self.load(chunk)?; }
        self.cached_openings(local)
    }

    pub fn has_mask(&self) -> bool { self.opaque.len() == N * N }

    pub(crate) fn cached_openings(&mut self, local: glam::IVec3) -> Option<CameraVisibility> {
        if !self.has_mask() || local.min_element() < 0 || local.max_element() >= N as i32 { return None; }
        self.seen.clone_from(&self.opaque);
        if self.solid_cells == 0 { return Some(CameraVisibility::OPEN); }
        let cell = ((local.y as usize * N + local.z as usize) * N) + local.x as usize;
        // An embedded/near-clipped camera cannot prove any side invisible.
        if self.seen[cell / N] & (1 << (cell % N)) != 0 { return None; }
        // Propagate actual direction ranges inside the camera chunk too;
        // outward-only connectivity still allowed rays to bend around walls.
        Some(self.camera_component(cell, local))
    }

    fn camera_component(&mut self, start: usize, camera: glam::IVec3) -> CameraVisibility {
        use glam::IVec3;
        const STEPS: [IVec3; 6] = [IVec3::NEG_X, IVec3::X, IVec3::NEG_Y, IVec3::Y, IVec3::NEG_Z, IVec3::Z];
        let mut result = CameraVisibility { openings: [0; 6], rays: [RayCone::EMPTY; 6] };
        self.rays.clear();
        self.rays.resize(N * N * N, RayCone::EMPTY);
        self.stack.clear();
        self.stack.push(start as u16);
        self.seen[start / N] |= 1 << (start % N);
        self.rays[start] = RayCone::OPEN;
        let mut head = 0;
        // Each edge increases Manhattan distance from the camera. FIFO order
        // therefore collects every predecessor's rays before processing a cell.
        while let Some(&cell) = self.stack.get(head) {
            head += 1;
            let cell = cell as usize;
            let p = IVec3::new((cell % N) as i32, (cell / (N * N)) as i32, (cell / N % N) as i32);
            let rays = self.rays[cell];
            for (face, step) in STEPS.iter().enumerate() {
                let axis = face / 2;
                let toward_camera = if face & 1 == 0 { p[axis] > camera[axis] } else { p[axis] < camera[axis] };
                if toward_camera { continue; }
                let next = p + *step;
                let outside = next[axis] < 0 || next[axis] >= N as i32;
                let index = if outside { 0 } else { ((next.y as usize * N + next.z as usize) * N) + next.x as usize };
                if !outside && self.opaque[index / N] & (1 << (index % N)) != 0 { continue; }
                let outgoing = rays.through_voxel(p - camera, face);
                if outgoing.empty() { continue; }
                if outside {
                    let (u, v) = match axis { 0 => (p.z, p.y), 1 => (p.x, p.z), _ => (p.x, p.y) };
                    result.openings[face] |= 1u64 << ((v / 4) * 8 + u / 4);
                    result.rays[face].merge(outgoing);
                } else {
                    if self.seen[index / N] & (1 << (index % N)) == 0 {
                        self.seen[index / N] |= 1 << (index % N);
                        self.stack.push(index as u16);
                    }
                    self.rays[index].merge(outgoing);
                }
            }
        }
        result
    }

    fn component(&mut self, start: usize, cancelled: &AtomicBool) -> Option<FaceOpenings> {
        let mut openings = [0; 6];
        self.stack.clear();
        self.stack.push(start as u16);
        self.seen[start / N] |= 1 << (start % N);
        let mut visited = 0usize;
        while let Some(cell) = self.stack.pop() {
            visited += 1;
            if visited & 1023 == 1 && cancelled.load(Ordering::Relaxed) { return None; }
            let cell = cell as usize;
            let (row, x) = (cell / N, cell % N);
            let (y, z) = (row / N, row % N);
            let tile = |a: usize, b: usize| 1u64 << ((b / 4) * 8 + a / 4);
            if x == 0 { openings[0] |= tile(z, y); }
            if x == N - 1 { openings[1] |= tile(z, y); }
            if y == 0 { openings[2] |= tile(x, z); }
            if y == N - 1 { openings[3] |= tile(x, z); }
            if z == 0 { openings[4] |= tile(x, y); }
            if z == N - 1 { openings[5] |= tile(x, y); }
            let mut visit = |row: usize, x: usize| {
                if self.seen[row] & (1 << x) == 0 {
                    self.seen[row] |= 1 << x;
                    self.stack.push((row * N + x) as u16);
                }
            };
            if x > 0 { visit(row, x - 1); }
            if x + 1 < N { visit(row, x + 1); }
            if z > 0 { visit(row - 1, x); }
            if z + 1 < N { visit(row + 1, x); }
            if y > 0 { visit(row - N, x); }
            if y + 1 < N { visit(row + N, x); }
        }
        Some(openings)
    }
}
