//! Cached, bounded best-first routes through the current voxel collision world.
use super::*;
use glam::IVec2;

#[derive(Default)]
pub(super) struct Navigation {
    route: Vec<Vec3>,
    goal: Vec3,
    refresh: f32,
}

pub(super) fn safe_floor(world: &World, p: Vec3) -> bool {
    let cell = ((p - Vec3::Y * 0.1) / world.voxel_scale.meters())
        .floor()
        .as_ivec3();
    world.get(cell) != super::super::BlockId::Lava
}

/// Search radius around the start, in metres.
const REACH: f32 = 18.0;

/// Blocks read during one route search, kept in lazy pages around the start.
///
/// A search tests several thousand overlapping bodies. Each body covers a few
/// cells at one-metre voxels and over a hundred at quarter-metre voxels, and a
/// read outside the simulated chunks falls back to sampling the generator.
/// Reading each cell once makes the search cost follow the cells it visits,
/// with the same answers: the world does not change during a search.
struct Cells<'a> {
    world: &'a World,
    cfg: super::super::WorldSampleConfig,
    scale: f32,
    origin: IVec3,
    size: i32,
    /// 0 is unread, otherwise the block id plus one.
    blocks: std::cell::RefCell<Vec<Option<Box<[u16]>>>>,
}

impl<'a> Cells<'a> {
    fn new(world: &'a World, start: Vec3) -> Self {
        let scale = world.voxel_scale.meters();
        // The tallest body is under four metres; cells beyond the cube are
        // read from the world directly.
        let half = ((REACH + 4.0) / scale).ceil() as i32 + 2;
        Self {
            world,
            cfg: world.sample_config(),
            scale,
            origin: (start / scale).floor().as_ivec3() - IVec3::splat(half),
            size: half * 2,
            // Only touched pages allocate voxel storage; short routes stay small.
            blocks: std::cell::RefCell::new(Vec::new()),
        }
    }

    fn get(&self, p: IVec3) -> super::super::BlockId {
        let d = p - self.origin;
        if d.cmplt(IVec3::ZERO).any() || d.cmpge(IVec3::splat(self.size)).any() {
            return self.world.get(p);
        }
        // Preserve dense indexing without zeroing the entire search cube for
        // every route (over 11 MB at quarter-metre voxels).
        const PAGE_CELLS: usize = 4096;
        let index = ((d.y * self.size + d.z) * self.size + d.x) as usize;
        let mut blocks = self.blocks.borrow_mut();
        if blocks.is_empty() {
            blocks.resize_with((self.size as usize).pow(3).div_ceil(PAGE_CELLS), || None);
        }
        let page = blocks[index / PAGE_CELLS]
            .get_or_insert_with(|| vec![0; PAGE_CELLS].into_boxed_slice());
        let slot = &mut page[index % PAGE_CELLS];
        if *slot == 0 {
            *slot = self.world.get(p) as u16 + 1;
        }
        super::super::BlockId::from_u32(u32::from(*slot) - 1)
    }

    /// `free` through the memo.
    fn free(&self, pos: Vec3, kind: u32) -> bool {
        let (min, max) = body_bounds(pos, kind, self.scale);
        !super::super::collision::collides_with(self.cfg, min, max, IVec3::ZERO, |p| self.get(p), Some(self.world))
    }

    /// `factory::solid_point` through the memo.
    fn solid_point(&self, point: Vec3) -> bool {
        let p = point / self.scale;
        let cell = p.floor().as_ivec3();
        if cell.y > self.cfg.min_world_y() && !self.get(cell).is_solid() {
            return false;
        }
        factory::conduit_bounds(self.world, cell)
            .is_none_or(|bounds| bounds.iter().any(|&(a, b)| p.cmpge(a).all() && p.cmple(b).all()))
    }

    /// `supported` through the memo.
    fn supported(&self, p: Vec3, kind: u32) -> bool {
        let cell = ((p - Vec3::Y * 0.1) / self.scale).floor().as_ivec3();
        self.get(cell) != super::super::BlockId::Lava && (flying(kind) || self.solid_point(p - Vec3::Y * 0.15))
    }

    // Full body sweeps reject narrow passages and diagonal corner cutting.
    fn edge(&self, a: Vec3, b: Vec3, kind: u32) -> bool {
        let steps = ((b - a).length() / 0.18).ceil().max(1.0) as usize;
        (1..=steps).all(|i| {
            let p = a.lerp(b, i as f32 / steps as f32);
            self.free(p, kind) && self.supported(p, kind)
        })
    }
}

/// Shared flow field switch; off unless AXIOM_NAV_FLOW is set.
fn flow_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("AXIOM_NAV_FLOW").is_some())
}

const FLOW_HALF: i32 = 32;
const FLOW_EXPANSIONS: usize = 2048;
const FLOW_MAX_AGE: f32 = 1.0;

thread_local! {
    static FLOW: std::cell::RefCell<FlowCache> = std::cell::RefCell::new(FlowCache::default());
}

/// One breadth-first cost lattice (XZ, one metre cells) around a goal. Every
/// chaser of that goal reads a step direction without its own search.
#[derive(Default)]
pub(super) struct FlowCache {
    goal: Vec3,
    kind: u32,
    age: f32,
    valid: bool,
    samples: u32,
    prev_samples: u32,
    /// 0..4 = step toward the goal (+x, -x, +z, -z); 255 = unreached.
    dir: Vec<u8>,
    floor_y: Vec<f32>,
    /// Cells whose stored step passed the edit re-check since the last build.
    verified: Vec<bool>,
}

const STEPS: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

impl FlowCache {
    fn index(&self, c: IVec2) -> Option<usize> {
        let s = FLOW_HALF * 2;
        let (x, z) = (c.x + FLOW_HALF, c.y + FLOW_HALF);
        (x >= 0 && z >= 0 && x < s && z < s).then(|| (z * s + x) as usize)
    }

    fn build(&mut self, world: &World, goal: Vec3, kind: u32) {
        let s = (FLOW_HALF * 2) as usize;
        self.dir.clear();
        self.dir.resize(s * s, 255);
        self.floor_y.clear();
        self.floor_y.resize(s * s, 0.0);
        self.verified.clear();
        self.verified.resize(s * s, false);
        self.goal = goal;
        self.kind = kind;
        self.age = 0.0;
        self.prev_samples = self.samples;
        self.samples = 0;
        self.valid = true;
        let gc = IVec2::new(goal.x.floor() as i32, goal.z.floor() as i32);
        let cells = Cells::new(world, goal);
        let center = |c: IVec2, y: f32| Vec3::new(c.x as f32 + 0.5, y, c.y as f32 + 0.5);
        let mut queue = std::collections::VecDeque::new();
        if let Some(i) = self.index(IVec2::ZERO) {
            self.dir[i] = 4;
            self.floor_y[i] = goal.y;
            queue.push_back(IVec2::ZERO);
        }
        let mut expanded = 0;
        while let Some(c) = queue.pop_front() {
            expanded += 1;
            if expanded > FLOW_EXPANSIONS {
                break;
            }
            let Some(ci) = self.index(c) else { continue };
            let pc = if c == IVec2::ZERO { goal } else { center(c + gc, self.floor_y[ci]) };
            for (k, (dx, dz)) in STEPS.iter().enumerate() {
                let n = c + IVec2::new(*dx, *dz);
                let Some(ni) = self.index(n) else { continue };
                if self.dir[ni] != 255 {
                    continue;
                }
                for dy in [0.0, 1.0, -1.0] {
                    let pn = center(n + gc, pc.y + dy);
                    if cells.edge(pn, pc, kind) {
                        // Step from n back to c is the opposite of k.
                        self.dir[ni] = (k ^ 1) as u8;
                        self.floor_y[ni] = pn.y;
                        queue.push_back(n);
                        break;
                    }
                }
            }
        }
    }

    /// Horizontal unit direction toward `goal` from `pos`, or None when the
    /// position lies outside the lattice or was not reached.
    pub(super) fn sample(&mut self, world: &World, goal: Vec3, pos: Vec3, kind: u32, dt: f32) -> Option<Vec3> {
        // Every chaser samples once per tick, so scale dt by the estimated callers
        // (last cycle's samples * dt / max age); otherwise N actors age it N times fast.
        self.samples += 1;
        let callers = ((self.prev_samples as f32 * dt / FLOW_MAX_AGE).ceil() as u32).max(1);
        self.age += dt / callers as f32;
        // Edit storms: after an invalidation, rebuild at most every 0.2 s; callers
        // fall back to their own route search meanwhile.
        // A moved goal is throttled the same way, so a fleeing target cannot force
        // a full lattice rebuild every tick.
        let moved = (goal - self.goal).length_squared() > 6.25;
        if self.valid != moved && self.kind == kind && self.age < 0.2 && self.samples > 0 {
            return None;
        }
        if !self.valid || self.kind != kind || self.age > FLOW_MAX_AGE || (goal - self.goal).length_squared() > 6.25 {
            self.build(world, goal, kind);
        }
        let rel = IVec2::new(pos.x.floor() as i32 - self.goal.x.floor() as i32, pos.z.floor() as i32 - self.goal.z.floor() as i32);
        let d = *self.dir.get(self.index(rel)?)?;
        let (dx, dz) = *STEPS.get(d as usize)?;
        // Edit invalidation: re-check the one stored step; a blocked step (block
        // placed or removed since the build) forces a rebuild on the next call.
        // Each cell's step is verified once per build (edits show up by the next
        // rebuild, at most FLOW_MAX_AGE later), so 1,000 chasers do not each
        // rebuild a block cache per tick.
        if d < 4 && !self.verified.get(self.index(rel)?).copied().unwrap_or(true) {
            let ri = self.index(rel)?;
            let nrel = rel + IVec2::new(dx, dz);
            if let Some(ni) = self.index(nrel) {
                let gc = IVec2::new(self.goal.x.floor() as i32, self.goal.z.floor() as i32);
                let at = |c: IVec2, y: f32| Vec3::new((c.x + gc.x) as f32 + 0.5, y, (c.y + gc.y) as f32 + 0.5);
                let (a, b) = (at(rel, self.floor_y[ri]), at(nrel, self.floor_y[ni]));
                if !Cells::new(world, a).edge(a, b, kind) {
                    self.valid = false;
                    // Never hand out the stale step; caller falls back to its own route.
                    return None;
                }
            }
            if let Some(v) = self.verified.get_mut(ri) {
                *v = true;
            }
        }
        Some(Vec3::new(dx as f32, 0.0, dz as f32))
    }
}

impl super::Adventure {
    /// Read-only navigation state for the dev engine.
    pub fn nav_observe(&self, world: &World) -> serde_json::Value {
        let rows: Vec<serde_json::Value> = self
            .enemies
            .iter()
            .take(16)
            .map(|e| {
                let n = &e.navigation;
                serde_json::json!({
                    "route_len": n.route.len(),
                    "goal": [n.goal.x, n.goal.y, n.goal.z],
                    "refresh": n.refresh,
                    "goal_safe_floor": safe_floor(world, n.goal),
                    "next": n.route.first().map(|p| [p.x, p.y, p.z]),
                })
            })
            .collect();
        serde_json::json!({
            "enemy_count": self.enemies.len(),
            "flow_enabled": flow_enabled(),
            "reach_m": REACH,
            "routes": rows,
        })
    }
}

impl Navigation {
    pub fn heading(
        &mut self,
        world: &World,
        pos: Vec3,
        goal: Vec3,
        kind: u32,
        dt: f32,
        slot: u32,
        budget: &mut usize,
    ) -> Vec3 {
        if flow_enabled() {
            if let Some(d) = FLOW.with(|f| f.borrow_mut().sample(world, goal, pos, kind, dt)) {
                return d;
            }
        }
        self.refresh -= dt;
        if (goal - self.goal).length_squared() > 6.25 {
            self.route.clear();
            self.refresh = 0.0;
        }
        while self
            .route
            .last()
            .is_some_and(|p| (*p - pos).length_squared() < 0.25)
        {
            self.route.pop();
        }
        // At most one actor searches per frame; collision still resolves every tick.
        if self.refresh <= 0.0 && *budget > 0 {
            *budget -= 1;
            self.refresh = 0.65 + (slot % 5) as f32 * 0.07;
            self.goal = goal;
            let started = std::time::Instant::now();
            self.route = route(world, pos, goal, kind);
            crate::gameplay_trace::note("nav.route", started.elapsed().as_secs_f64() * 1000.0);
        }
        let target = self.route.last().copied().unwrap_or(goal);
        ((target - pos) * Vec3::new(1.0, 0.0, 1.0)).normalize_or_zero()
    }
}

fn route(world: &World, start: Vec3, goal: Vec3, kind: u32) -> Vec<Vec3> {
    // A route cares about the local obstacle. A long-range direct sweep used
    // to pull cold terrain into the gameplay thread far beyond the search box.
    let goal = start + (goal - start).clamp_length_max(REACH);
    let cells = Cells::new(world, start);
    if cells.edge(start, goal, kind) {
        return vec![goal];
    }
    struct Node {
        p: Vec3,
        parent: usize,
        cost: f32,
        closed: bool,
    }
    let mut nodes = vec![Node {
        p: start,
        parent: 0,
        cost: 0.0,
        closed: false,
    }];
    let heuristic = |p: Vec3| (p - goal).length();
    // Total-order key of an f32 cost, so heap order matches `total_cmp`.
    let order_key = |f: f32| {
        let b = f.to_bits();
        if b >> 31 == 1 { !b } else { b | 0x8000_0000 }
    };
    // Cells of 0.2 m: any node within the 0.2 m merge radius is in a neighbour cell.
    let cell_of = |p: Vec3| {
        (
            (p.x / 0.2).floor() as i32,
            (p.y / 0.2).floor() as i32,
            (p.z / 0.2).floor() as i32,
        )
    };
    let mut grid: std::collections::HashMap<(i32, i32, i32), Vec<usize>> =
        std::collections::HashMap::new();
    grid.entry(cell_of(start)).or_default().push(0);
    let mut heap = std::collections::BinaryHeap::new();
    heap.push(std::cmp::Reverse((order_key(heuristic(start)), 0usize)));
    let mut best = 0;
    for _ in 0..96 {
        let index = loop {
            let Some(std::cmp::Reverse((key, i))) = heap.pop() else {
                break None;
            };
            if !nodes[i].closed && key == order_key(nodes[i].cost + heuristic(nodes[i].p)) {
                break Some(i);
            }
        };
        let Some(index) = index else {
            break;
        };
        nodes[index].closed = true;
        let p = nodes[index].p;
        if heuristic(p) < heuristic(nodes[best].p) {
            best = index;
        }
        if heuristic(p) < 1.0 {
            best = index;
            break;
        }
        for (x, z) in [
            (1., 0.),
            (-1., 0.),
            (0., 1.),
            (0., -1.),
            (1., 1.),
            (1., -1.),
            (-1., 1.),
            (-1., -1.),
        ] {
            if nodes.len() >= 384 {
                break;
            }
            let base = p + Vec3::new(x, 0.0, z) * 0.8;
            // Match the locomotor's one-metre hop and conservative step-down.
            let candidate = [0.0, 0.25, 0.5, 0.75, 1.0, -0.25, -0.5, -0.75]
                .into_iter()
                .map(|dy| base + Vec3::Y * dy)
                .find(|&q| {
                    if !cells.free(q, kind) || !cells.supported(q, kind) {
                        return false;
                    }
                    if (q.y - p.y).abs() < 0.01 {
                        return cells.edge(p, q, kind);
                    }
                    let high = p.y.max(q.y) + 0.15;
                    let a = Vec3::new(p.x, high, p.z);
                    let b = Vec3::new(q.x, high, q.z);
                    (0..=8).all(|i| cells.free(a.lerp(b, i as f32 / 8.0), kind))
                });
            let Some(q) = candidate else { continue };
            if (q - start).length_squared() > REACH * REACH {
                continue;
            }
            let cost = nodes[index].cost + (q - p).length();
            let (cx, cy, cz) = cell_of(q);
            let mut existing = None;
            for dx in -1..=1 {
                for dy in -1..=1 {
                    for dz in -1..=1 {
                        if let Some(list) = grid.get(&(cx + dx, cy + dy, cz + dz)) {
                            for &i in list {
                                if (nodes[i].p - q).length_squared() < 0.04
                                    && existing.map_or(true, |e| i < e)
                                {
                                    existing = Some(i);
                                }
                            }
                        }
                    }
                }
            }
            if let Some(existing) = existing {
                if cost < nodes[existing].cost {
                    nodes[existing].cost = cost;
                    nodes[existing].parent = index;
                    nodes[existing].closed = false;
                    heap.push(std::cmp::Reverse((
                        order_key(cost + heuristic(nodes[existing].p)),
                        existing,
                    )));
                }
            } else {
                grid.entry((cx, cy, cz)).or_default().push(nodes.len());
                heap.push(std::cmp::Reverse((
                    order_key(cost + heuristic(q)),
                    nodes.len(),
                )));
                nodes.push(Node {
                    p: q,
                    parent: index,
                    cost,
                    closed: false,
                });
            }
        }
    }
    let mut result = Vec::new();
    while best != 0 {
        result.push(nodes[best].p);
        best = nodes[best].parent;
    }
    result
}

pub(super) fn up_at(world: &World, pos: Vec3) -> Vec3 {
    if world.world_type != crate::world::WorldType::Manyfold {
        return Vec3::Y;
    }
    let g = engine_worldgen::manyfold::acceleration_for(world.generator_version, pos);
    (-g).try_normalize().unwrap_or(Vec3::Y)
}

/// Body clearance. World-up creatures keep the axis-aligned box; a tilted shell
/// uses a short column along local up so the body stands on the floor it walks.
pub(super) fn clear(world: &World, pos: Vec3, kind: u32, up: Vec3) -> bool {
    if up.dot(Vec3::Y) > 0.999 {
        return free(world, pos, kind);
    }
    let s = world.voxel_scale.meters();
    let height = 1.6;
    let steps = (height / s).ceil().max(1.0) as i32;
    let side = up.cross(if up.z.abs() < 0.9 { Vec3::Z } else { Vec3::X }).normalize_or_zero() * 0.28;
    for i in 0..=steps {
        let p = pos + up * (height * i as f32 / steps as f32);
        for sample in [p, p + side, p - side] {
            if world.solid((sample / s).floor().as_ivec3()) {
                return false;
            }
        }
    }
    true
}

pub(super) fn on_floor(world: &World, pos: Vec3, up: Vec3) -> bool {
    if up.dot(Vec3::Y) > 0.999 {
        return factory::solid_point(world, pos - Vec3::Y * 0.65);
    }
    let s = world.voxel_scale.meters();
    world.solid(((pos - up * 0.35) / s).floor().as_ivec3())
}

/// Physics continues during windups and stagger, so a midair attacker cannot freeze.
pub(super) fn gravity(e: &mut Enemy, world: &World, dt: f32) {
    if flying(e.kind) {
        return;
    }
    let up = up_at(world, e.pos);
    e.up = up;
    if up.dot(Vec3::Y) > 0.999 {
        e.velocity.y = (e.velocity.y - dt * 14.0).max(-14.0);
        let dy = e.velocity.y * dt;
        let steps = (dy.abs() / 0.18).ceil().max(1.0) as usize;
        for _ in 0..steps {
            let q = e.pos + Vec3::Y * (dy / steps as f32);
            if free(world, q, e.kind) {
                e.pos = q;
            } else {
                e.velocity.y = 0.0;
                break;
            }
        }
        return;
    }
    let g = engine_worldgen::manyfold::acceleration_for(world.generator_version, e.pos);
    e.velocity += g * dt;
    let falling = e.velocity.dot(-up);
    if falling > 14.0 {
        e.velocity -= -up * (falling - 14.0);
    }
    let delta = e.velocity * dt;
    let steps = (delta.length() / 0.18).ceil().max(1.0) as usize;
    for _ in 0..steps {
        let q = e.pos + delta / steps as f32;
        if clear(world, q, e.kind, up) {
            e.pos = q;
        } else {
            let into = e.velocity.dot(-up);
            if into > 0.0 {
                e.velocity += up * into;
            }
            break;
        }
    }
}
