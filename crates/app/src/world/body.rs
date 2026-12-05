//! Shared body controller contract: one fixed-step lifecycle for vessels, missiles,
//! quarries, trains, drones and golems. Configs come from `assets/bodies.ron`.
//! Integer milli-block state only, so stepping is deterministic and saveable.
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum BodyCapability { Thrust, Rail, TargetSeek, PathFollow, ToolUse, Cargo }

#[derive(Clone, Debug, Deserialize)]
pub struct BodyConfig {
    pub kind: String,
    pub capabilities: Vec<BodyCapability>,
    pub max_speed: i32,
    pub accel: i32,
    pub turn: i32,
    pub range: i32,
    /// Most cells one assembled body of this kind may hold; 0 means no cap set.
    #[serde(default)]
    pub max_cells: u16,
    /// A broken joint splits the body into separate bodies with new ids.
    #[serde(default)]
    pub detach_on_break: bool,
    /// Clear lane length in blocks for demo bodies; 0 keeps the legacy drive.
    #[serde(default)]
    pub demo_lane: u16,
    /// Cargo slots for bodies with `Cargo`; 0 means the body carries nothing.
    #[serde(default)]
    pub cargo_slots: u16,
}

impl BodyConfig {
    pub fn has(&self, cap: BodyCapability) -> bool { self.capabilities.contains(&cap) }
}

/// Action a body controller asks to perform on a fixed step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyAction { Move, UseTool, Store }

/// Why a body may not perform an action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionReject { MissingToolUse, MissingCargo, NoCargoSlots }

/// Result of `BodyConfig::check_action`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionCheck { Allowed, Rejected(ActionReject) }

impl BodyConfig {
    /// Deterministic per-step gate: no floats, no allocation, same input gives same answer.
    pub fn check_action(&self, action: BodyAction) -> ActionCheck {
        match action {
            BodyAction::Move => ActionCheck::Allowed,
            BodyAction::UseTool if !self.has(BodyCapability::ToolUse) => ActionCheck::Rejected(ActionReject::MissingToolUse),
            BodyAction::UseTool => ActionCheck::Allowed,
            BodyAction::Store if !self.has(BodyCapability::Cargo) => ActionCheck::Rejected(ActionReject::MissingCargo),
            BodyAction::Store if self.cargo_slots == 0 => ActionCheck::Rejected(ActionReject::NoCargoSlots),
            BodyAction::Store => ActionCheck::Allowed,
        }
    }
}

const BODIES_RON: &str = include_str!("../../../../assets/bodies.ron");

/// Parsed body configs; empty if the asset is malformed.
pub fn configs() -> Vec<BodyConfig> {
    table().to_vec()
}

/// The asset parsed once per process. The text is compiled in, so every read
/// gives the same rows as parsing it again would.
fn table() -> &'static [BodyConfig] {
    static TABLE: std::sync::OnceLock<Vec<BodyConfig>> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| ron::from_str(BODIES_RON).unwrap_or_default())
}

/// First row for `kind`, borrowed from the parsed table: no parse and no
/// allocation, for callers that run every fixed step.
pub fn config_ref(kind: &str) -> Option<&'static BodyConfig> {
    table().iter().find(|c| c.kind == kind)
}

pub fn config_for(kind: &str) -> Option<BodyConfig> {
    config_ref(kind).cloned()
}

/// Saveable controller state in milli-blocks (1D along the body's guide).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BodyState { pub pos: i32, pub speed: i32, pub travelled: i32 }

/// Where a body is heading this step. Ineligible requests are ignored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyGoal { Idle, Thrust(i32), Rail(i32), Target(i32), Path(i32) }

pub trait BodyController {
    /// Advance one fixed step; returns false when the goal is ineligible or finished.
    fn step(&mut self, cfg: &BodyConfig, goal: BodyGoal) -> bool;
}

impl BodyController for BodyState {
    fn step(&mut self, cfg: &BodyConfig, goal: BodyGoal) -> bool {
        let (cap, dest) = match goal {
            BodyGoal::Idle => { self.speed = self.speed.saturating_sub(cfg.accel).max(0); return false; }
            BodyGoal::Thrust(d) => (BodyCapability::Thrust, d),
            BodyGoal::Rail(d) => (BodyCapability::Rail, d),
            BodyGoal::Target(d) => (BodyCapability::TargetSeek, d),
            BodyGoal::Path(d) => (BodyCapability::PathFollow, d),
        };
        if !cfg.has(cap) { return false; }
        // Saturating throughout: a loaded save may hold any i32 for the
        // position, speed or destination, and none of them may overflow here.
        // Values in the normal range step exactly as before.
        let to = dest.saturating_sub(self.pos);
        if to == 0 { self.speed = 0; return false; }
        let dir = to.signum();
        self.speed = self.speed.saturating_add(cfg.accel).min(cfg.max_speed).min(to.saturating_abs()).max(0);
        self.pos = self.pos.saturating_add(dir.saturating_mul(self.speed));
        self.travelled = self.travelled.saturating_add(self.speed);
        if cfg.range > 0 && self.travelled > cfg.range { self.speed = 0; return false; }
        true
    }
}

/// Personal chassis: a body with a power source. Empty fuel blocks steering.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Chassis { pub body: BodyState, pub fuel: i32 }

impl Chassis {
    pub fn refuel(&mut self, amount: i32) { self.fuel = self.fuel.saturating_add(amount.max(0)); }
    /// Steer toward `dest`; each moved cell burns one fuel. Returns false when blocked.
    pub fn steer(&mut self, cfg: &BodyConfig, dest: i32) -> bool {
        if self.fuel <= 0 { self.body.speed = 0; return false; }
        let before = self.body.travelled;
        let moved = self.body.step(cfg, BodyGoal::Thrust(dest));
        self.fuel = (self.fuel - (self.body.travelled - before)).max(0);
        moved
    }
}

use crate::world::factory::drone as drones;

/// Version of the drone request contract. Later program sources (V02 VM, V03
/// UI) feed this queue and must keep these actions and results.
pub const DRONE_REQUEST_VERSION: u8 = 1;
/// Most requests one drone may hold queued; pushes past this are refused.
pub const MAX_DRONE_QUEUE: usize = 64;

/// One bounded action a drone program may queue. Positions are block cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
pub enum DroneRequest { MoveTo([i32; 3]), Pick, Drop, Charge }

impl DroneRequest {
    /// The drones.ron widget whose cost this request draws.
    fn widget(self) -> &'static str {
        match self { Self::MoveTo(_) => "Move to", Self::Pick => "Pick up", Self::Drop => "Drop off", Self::Charge => "Return to charger" }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DroneFault { EmptyBattery, CargoFull, OutOfRange }

/// Outcome of one request: finished, still running (stays queued), or refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestResult { Done, Yield, Fault(DroneFault) }

fn full_battery() -> u32 { u32::MAX }
fn request_version() -> u8 { DRONE_REQUEST_VERSION }

/// The drones.ron class row for `name`.
pub fn drone_class(name: &str) -> Option<&'static drones::DroneClass> {
    drones::table().drones.iter().find(|c| c.name == name)
}

/// The bodies.ron row a drone class drives.
pub fn drone_body(name: &str) -> Option<&'static BodyConfig> {
    config_ref(&drone_class(name)?.body)
}

/// Saveable drone worker: a request queue, battery and cargo count on a body.
/// Fields missing from a save load as an empty queue and a full battery.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
pub struct DroneWorker {
    /// drones.ron class name.
    #[serde(default)]
    pub class: String,
    #[serde(default = "request_version")]
    pub version: u8,
    /// Position in milli-blocks.
    #[serde(default)]
    pub pos: [i32; 3],
    /// Charging station cell, if any.
    #[serde(default)]
    pub station: Option<[i32; 3]>,
    #[serde(default)]
    pub queue: Vec<DroneRequest>,
    /// Stored charge, clamped to the class capacity each step.
    #[serde(default = "full_battery")]
    pub battery: u32,
    #[serde(default)]
    pub cargo: u32,
}

impl DroneWorker {
    pub fn new(class: &str, cell: [i32; 3], station: Option<[i32; 3]>) -> Self {
        Self { class: class.to_string(), version: DRONE_REQUEST_VERSION, pos: cell.map(|v| v.saturating_mul(1000)), station, queue: Vec::new(), battery: full_battery(), cargo: 0 }
    }

    /// Queue a request at the back; false when the queue is full.
    pub fn push(&mut self, r: DroneRequest) -> bool {
        if self.queue.len() >= MAX_DRONE_QUEUE { return false; }
        self.queue.push(r);
        true
    }

    /// Put a request at the head (e.g. Charge on brownout); false when full.
    pub fn interrupt(&mut self, r: DroneRequest) -> bool {
        if self.queue.len() >= MAX_DRONE_QUEUE { return false; }
        self.queue.insert(0, r);
        true
    }

    fn at_station(&self) -> bool {
        let range = drones::table().charging_station.as_ref().map_or(0, |s| s.range as i32);
        let cell = self.pos.map(|v| v.div_euclid(1000));
        self.station.is_some_and(|s| (0..3).all(|k| cell[k].saturating_sub(s[k]).saturating_abs() <= range))
    }

    /// One fixed step: runs at most `max_requests_per_step` requests from the
    /// head. Done pops; Yield or EmptyBattery keeps the request and ends the
    /// step; other faults drop the request and end the step.
    pub fn step(&mut self) -> Vec<RequestResult> {
        let mut out = Vec::new();
        let (Some(class), Some(cfg)) = (drone_class(&self.class), drone_body(&self.class)) else { return out };
        self.battery = self.battery.min(class.battery_capacity);
        while out.len() < class.max_requests_per_step as usize {
            let Some(&req) = self.queue.first() else { break };
            let r = self.run(class, cfg, req);
            out.push(r);
            match r {
                RequestResult::Done => { self.queue.remove(0); }
                RequestResult::Yield | RequestResult::Fault(DroneFault::EmptyBattery) => break,
                RequestResult::Fault(_) => { self.queue.remove(0); break; }
            }
        }
        self.battery = self.battery.saturating_sub(class.idle_draw);
        out
    }

    fn run(&mut self, class: &drones::DroneClass, cfg: &BodyConfig, req: DroneRequest) -> RequestResult {
        if req == DroneRequest::Charge {
            if !self.at_station() { return RequestResult::Fault(DroneFault::OutOfRange); }
            self.battery = drones::charge_step(class, self.battery).0;
            return if self.battery >= class.battery_capacity { RequestResult::Done } else { RequestResult::Yield };
        }
        if self.battery == 0 { return RequestResult::Fault(DroneFault::EmptyBattery); }
        let cost = drones::table().widgets.iter().find(|w| w.name == req.widget()).map_or(0, |w| w.cost);
        match req {
            DroneRequest::MoveTo(cell) => {
                let target = cell.map(|v| v.saturating_mul(1000));
                if cfg.range > 0 && (0..3).any(|k| target[k].saturating_sub(self.pos[k]).saturating_abs() > cfg.range) {
                    return RequestResult::Fault(DroneFault::OutOfRange);
                }
                self.battery = self.battery.saturating_sub(cost);
                let max = cfg.max_speed.max(0);
                for k in 0..3 {
                    self.pos[k] = self.pos[k].saturating_add(target[k].saturating_sub(self.pos[k]).clamp(-max, max));
                }
                if self.pos == target { RequestResult::Done } else { RequestResult::Yield }
            }
            DroneRequest::Pick => {
                if self.cargo >= class.cargo_slots { return RequestResult::Fault(DroneFault::CargoFull); }
                self.battery = self.battery.saturating_sub(cost);
                self.cargo += 1;
                RequestResult::Done
            }
            DroneRequest::Drop => {
                self.battery = self.battery.saturating_sub(cost);
                self.cargo = self.cargo.saturating_sub(1);
                RequestResult::Done
            }
            DroneRequest::Charge => RequestResult::Done,
        }
    }
}

/// Steam locomotive: tractive effort scales with boiler pressure (permille of
/// rated). Empty firebox or no steam stops it; it coasts down, never explodes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Locomotive { pub body: BodyState, pub fuel: i32, pub pressure_permille: i32 }

impl Locomotive {
    /// One fixed step toward `dest`: burns one fuel per tick under power.
    pub fn step(&mut self, cfg: &BodyConfig, dest: i32) -> bool {
        if self.fuel <= 0 || self.pressure_permille <= 0 {
            self.body.speed = (self.body.speed - cfg.accel).max(0);
            return false;
        }
        let capped = BodyConfig { max_speed: cfg.max_speed * self.pressure_permille.min(1000) / 1000, ..cfg.clone() };
        self.fuel -= 1;
        self.body.step(&capped, BodyGoal::Rail(dest))
    }
}

/// Joint between two cells of an assembled body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JointKind { Fixed, Hinge, Slide }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Joint { pub a: u16, pub b: u16, pub kind: JointKind, pub limit: i32 }

/// Assembled moving structure: cells relative to origin, joints, 1D guide state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assembly {
    pub id: u32, pub kind: String, pub origin: [i32; 3], pub cells: Vec<[i32; 3]>, pub joints: Vec<Joint>, pub state: BodyState,
    /// Blocked fault: the last origin move met a solid cell outside the body.
    pub blocked: bool,
    /// Where this body is heading; a new body waits at `Idle`.
    pub goal: BodyGoal,
}

/// Destination every body drove to before goals were saved per body.
pub const LEGACY_DEST: i32 = i32::MAX / 2;

/// The goal that drives a body of `kind` to `dest` along its guide.
fn drive_goal(kind: &str, dest: i32) -> BodyGoal {
    if config_ref(kind).is_some_and(|c| c.has(BodyCapability::Rail)) { BodyGoal::Rail(dest) } else { BodyGoal::Thrust(dest) }
}

/// Most assembled bodies one world holds.
const MAX_BODIES: usize = 256;
/// Cell cap for a kind whose row sets no `max_cells`.
const DEFAULT_MAX_CELLS: usize = 512;
/// Save bounds: longest kind name, and most cells (or joints) one saved body holds.
const MAX_KIND_BYTES: usize = 32;
const MAX_SAVED_CELLS: usize = u16::MAX as usize;

/// Lowest and highest cell of a body where it is now (origin plus cell), or
/// `None` for a body with no cells.
fn body_box(b: &Assembly) -> Option<([i32; 3], [i32; 3])> {
    let at = |c: &[i32; 3]| [b.origin[0].saturating_add(c[0]), b.origin[1].saturating_add(c[1]), b.origin[2].saturating_add(c[2])];
    let first = at(b.cells.first()?);
    Some(b.cells.iter().map(at).fold((first, first), |(lo, hi), p| {
        ([lo[0].min(p[0]), lo[1].min(p[1]), lo[2].min(p[2])], [hi[0].max(p[0]), hi[1].max(p[1]), hi[2].max(p[2])])
    }))
}

/// Cheap first test for `bodies_meet`: could `a`, moved up to `shift` blocks
/// along the guide, touch `o`'s box at all.
fn boxes_meet(a: &Assembly, o: &Assembly, shift: i32) -> bool {
    let (Some((alo, ahi)), Some((olo, ohi))) = (body_box(a), body_box(o)) else { return false };
    let (lo, hi) = (alo[0].saturating_add(shift.min(0)), ahi[0].saturating_add(shift.max(0)));
    lo <= ohi[0] && olo[0] <= hi && (1..3).all(|k| alo[k] <= ohi[k] && olo[k] <= ahi[k])
}

/// Does any cell of `a`, moved `shift` blocks along the guide, sit in a cell
/// of `o` where `o` is now.
fn bodies_meet(a: &Assembly, o: &Assembly, shift: i32) -> bool {
    let there = |q: &[i32; 3]| [o.origin[0].saturating_add(q[0]), o.origin[1].saturating_add(q[1]), o.origin[2].saturating_add(q[2])];
    // Two large bodies side by side ask every time one crosses a block, so a
    // large `o` is looked up in a sorted copy of its world cells (n log n)
    // instead of scanned per cell of `a` (n times m). Same answer either way.
    let sorted: Vec<[i32; 3]> = if o.cells.len() > 16 {
        let mut s: Vec<[i32; 3]> = o.cells.iter().map(there).collect();
        s.sort_unstable();
        s
    } else {
        Vec::new()
    };
    a.cells.iter().any(|c| {
        let p = [a.origin[0].saturating_add(c[0]).saturating_add(shift), a.origin[1].saturating_add(c[1]), a.origin[2].saturating_add(c[2])];
        if sorted.is_empty() { o.cells.iter().any(|q| there(q) == p) } else { sorted.binary_search(&p).is_ok() }
    })
}

/// Would the world refuse `b` moving `shift` blocks along the guide: some
/// target cell is solid and is neither one of the body's cells nor inside the
/// footprint it was assembled in (`back` whole blocks behind its origin).
fn world_hit(b: &Assembly, shift: i32, back: i32, solid: &impl Fn([i32; 3]) -> bool) -> bool {
    // A blocked body asks again every step, so a large body looks its own
    // cells up in a sorted copy (n log n) instead of scanning them (n squared).
    // The answer is the same either way.
    let sorted: Vec<[i32; 3]> = if b.cells.len() > 16 {
        let mut s = b.cells.clone();
        s.sort_unstable();
        s
    } else {
        Vec::new()
    };
    let has = |c: &[i32; 3]| if sorted.is_empty() { b.cells.contains(c) } else { sorted.binary_search(c).is_ok() };
    b.cells.iter().any(|c| {
        let own = [c[0].saturating_add(shift), c[1], c[2]];
        !has(&own)
            && !has(&[own[0].saturating_add(back), c[1], c[2]])
            && solid([b.origin[0].saturating_add(own[0]), b.origin[1].saturating_add(c[1]), b.origin[2].saturating_add(c[2])])
    })
}

#[derive(Clone, Debug, Default)]
pub struct BodyWorld { pub bodies: Vec<Assembly>, next: u32 }

impl BodyWorld {
    pub fn spawn(&mut self, kind: &str, origin: [i32; 3], cells: Vec<[i32; 3]>, joints: Vec<Joint>) -> Option<u32> {
        let cfg = config_for(kind)?;
        // The kind's cell cap (0 = none set) and the body cap bound the record.
        if cells.is_empty() || (cfg.max_cells > 0 && cells.len() > usize::from(cfg.max_cells)) || self.bodies.len() >= MAX_BODIES {
            return None;
        }
        self.next = self.next.checked_add(1)?;
        let id = self.next;
        self.bodies.push(Assembly { id, kind: kind.to_string(), origin, cells, joints, state: BodyState::default(), blocked: false, goal: BodyGoal::Idle });
        Some(id)
    }

    /// Spawn a demo body and drive it. With `demo_lane` set on the kind's row
    /// it starts on top of the highest solid cell in the lane (x from 0 to the
    /// lane end past its cells, z 0) and drives to the lane end; with 0 it
    /// starts at the origin and drives the legacy distance.
    pub fn seed_demo(&mut self, kind: &str, cells: Vec<[i32; 3]>, joints: Vec<Joint>, solid: impl Fn([i32; 3]) -> bool) -> Option<u32> {
        let lane = i32::from(config_ref(kind)?.demo_lane);
        let (mut y, dest) = (0, LEGACY_DEST);
        let mut dest = dest;
        if lane > 0 {
            let reach = lane.saturating_add(cells.iter().map(|c| c[0]).max().unwrap_or(0));
            let low = cells.iter().map(|c| c[1]).min().unwrap_or(0);
            let top = (-64..=255).rev().find(|&h| (0..=reach).any(|x| solid([x, h, 0])));
            y = top.map_or(0, |t| t + 1 - low);
            dest = lane * 1000;
        }
        let id = self.spawn(kind, [0, y, 0], cells, joints)?;
        self.drive_one(id, Some(dest));
        Some(id)
    }

    /// Set every body's goal: drive to `dest` along its guide, or stop when
    /// `None`. Returns how many bodies were set.
    pub fn drive(&mut self, dest: Option<i32>) -> usize {
        for b in &mut self.bodies {
            b.goal = dest.map_or(BodyGoal::Idle, |d| drive_goal(&b.kind, d));
        }
        self.bodies.len()
    }

    /// Set one body's goal by id, leaving every other body as it is. Returns
    /// false when no body has that id.
    pub fn drive_one(&mut self, id: u32, dest: Option<i32>) -> bool {
        let Some(b) = self.bodies.iter_mut().find(|b| b.id == id) else { return false };
        b.goal = dest.map_or(BodyGoal::Idle, |d| drive_goal(&b.kind, d));
        true
    }

    /// Send one body `blocks` whole blocks along its guide from where it is
    /// now (negative heads back). Returns the destination in milli-blocks,
    /// or `None` when no body has that id.
    pub fn drive_by(&mut self, id: u32, blocks: i32) -> Option<i32> {
        let b = self.bodies.iter_mut().find(|b| b.id == id)?;
        let dest = b.state.pos.saturating_add(blocks.saturating_mul(1000)).clamp(-LEGACY_DEST, LEGACY_DEST);
        b.goal = drive_goal(&b.kind, dest);
        Some(dest)
    }

    /// Put a slide joint between one body's first cell and that cell's first
    /// face neighbour (index order). It breaks once the body has travelled
    /// `blocks` more whole blocks from now; setting it again moves the limit.
    /// Returns the limit in milli-blocks travelled.
    pub fn add_joint(&mut self, id: u32, blocks: i32) -> Result<i32, &'static str> {
        let b = self.bodies.iter_mut().find(|b| b.id == id).ok_or("No contraption has that number")?;
        let first = b.cells.first().copied().ok_or("That contraption needs two joined blocks")?;
        let other = b.cells.iter().position(|c| (0..3).map(|a| u64::from(first[a].abs_diff(c[a]))).sum::<u64>() == 1)
            .and_then(|k| u16::try_from(k).ok())
            .ok_or("That contraption needs two joined blocks")?;
        let limit = b.state.travelled.saturating_add(blocks.max(0).saturating_mul(1000));
        match b.joints.iter_mut().find(|j| (j.a, j.b) == (0, other) || (j.a, j.b) == (other, 0)) {
            Some(j) => { j.kind = JointKind::Slide; j.limit = limit; }
            None => b.joints.push(Joint { a: 0, b: other, kind: JointKind::Slide, limit }),
        }
        Ok(limit)
    }

    /// Drop one body record by id; the world's blocks stay as they are and
    /// the id is never reused. Returns its cell count, or `None` when no body
    /// has that id. Order of the remaining bodies is kept.
    pub fn remove(&mut self, id: u32) -> Option<usize> {
        let at = self.bodies.iter().position(|b| b.id == id)?;
        Some(self.bodies.remove(at).cells.len())
    }

    /// One line naming up to `most` bodies in id order: number, state and
    /// block count, then how many more there are.
    pub fn list_text(&self, most: usize) -> String {
        if self.bodies.is_empty() { return "No contraptions".to_string(); }
        let mut parts: Vec<String> = self.bodies.iter().take(most).map(|b| {
            let state = if b.blocked { "blocked" } else if b.goal == BodyGoal::Idle { "stopped" } else { "moving" };
            format!("{} {state} {} blocks", b.id, b.cells.len())
        }).collect();
        let rest = self.bodies.len().saturating_sub(most);
        if rest > 0 { parts.push(format!("{rest} more")); }
        format!("Contraptions: {}", parts.join(", "))
    }

    /// One line for one body: state, block count, origin cell, whole blocks
    /// travelled, and joint count. `None` when no body has that id.
    pub fn show_text(&self, id: u32) -> Option<String> {
        let b = self.bodies.iter().find(|b| b.id == id)?;
        let state = if b.blocked { "blocked" } else if b.goal == BodyGoal::Idle { "stopped" } else { "moving" };
        Some(format!(
            "Contraption {id}: {state}, {} blocks, at {} {} {}, moved {} blocks, joints {}",
            b.cells.len(), b.origin[0], b.origin[1], b.origin[2], b.state.travelled / 1000, b.joints.len()
        ))
    }

    /// World cells every body's blocks sit in. The blocks stay where the body
    /// was assembled, so the origin is taken back by the whole blocks moved
    /// (as in `prune`).
    fn claimed_cells(&self) -> Vec<[i32; 3]> {
        self.bodies.iter().flat_map(|b| {
            let home = b.origin[0].saturating_sub(b.state.pos.div_euclid(1000));
            b.cells.iter().map(move |c| [home.saturating_add(c[0]), b.origin[1].saturating_add(c[1]), b.origin[2].saturating_add(c[2])])
        }).collect()
    }

    /// Bodies whose goal is not `Idle`.
    pub fn driven_count(&self) -> usize { self.bodies.iter().filter(|b| b.goal != BodyGoal::Idle).count() }

    /// Assemble the face-connected solid cells around `seed` into one body of
    /// `kind`. Cells are gathered breadth first in a fixed neighbour order and
    /// stored relative to `seed`; a set larger than the kind's `max_cells` is
    /// refused, so the search never visits more than that many cells plus one.
    /// The world's blocks are left in place: the body is a record over them.
    pub fn assemble(&mut self, kind: &str, seed: [i32; 3], solid: impl Fn([i32; 3]) -> bool) -> Result<(u32, usize), &'static str> {
        const DIRS: [[i32; 3]; 6] = [[1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1]];
        let cfg = config_for(kind).ok_or("Unknown body kind")?;
        if self.bodies.len() >= MAX_BODIES { return Err("Body limit reached"); }
        if !solid(seed) { return Err("No block ahead"); }
        let cap = if cfg.max_cells == 0 { DEFAULT_MAX_CELLS } else { usize::from(cfg.max_cells) };
        let mut cells: Vec<[i32; 3]> = vec![[0, 0, 0]];
        let mut at = 0usize;
        while let Some(&c) = cells.get(at) {
            at += 1;
            for d in DIRS {
                let n = [c[0].saturating_add(d[0]), c[1].saturating_add(d[1]), c[2].saturating_add(d[2])];
                let world = [seed[0].saturating_add(n[0]), seed[1].saturating_add(n[1]), seed[2].saturating_add(n[2])];
                if cells.contains(&n) || !solid(world) { continue; }
                if cells.len() >= cap { return Err("Too many connected blocks"); }
                cells.push(n);
            }
        }
        // A block belongs to at most one body: refuse a set that shares a
        // world cell with an existing body.
        let mut taken = self.claimed_cells();
        taken.sort_unstable();
        let shared = cells.iter().any(|c| {
            let world = [seed[0].saturating_add(c[0]), seed[1].saturating_add(c[1]), seed[2].saturating_add(c[2])];
            taken.binary_search(&world).is_ok()
        });
        if shared { return Err("Those blocks are already a contraption"); }
        let count = cells.len();
        let id = self.spawn(kind, seed, cells, Vec::new()).ok_or("Body limit reached")?;
        Ok((id, count))
    }

    /// Step every body one fixed tick toward its own goal. No-op unless
    /// `enabled` (the world rule `contraptions`).
    /// `solid` answers for a world cell. A move into a solid cell that is not
    /// one of the body's own cells is refused: the body keeps its place, its
    /// speed drops to zero and it holds a blocked fault until a move succeeds.
    pub fn step(&mut self, enabled: bool, solid: impl Fn([i32; 3]) -> bool) {
        if !enabled { return; }
        // Bodies that advanced a whole block this step, in id order.
        let mut advanced: Vec<u32> = Vec::new();
        for i in 0..self.bodies.len() {
            let (before, rest) = self.bodies.split_at_mut(i);
            let Some((b, after)) = rest.split_first_mut() else { continue };
            if let Some(cfg) = config_ref(&b.kind) {
                let held = b.state;
                let goal = b.goal;
                b.state.step(cfg, b.goal);
                // Arrival: a body that reached its destination stops and waits at `Idle`.
                if let BodyGoal::Thrust(d) | BodyGoal::Rail(d) | BodyGoal::Target(d) | BodyGoal::Path(d) = b.goal {
                    if b.state.pos == d {
                        b.state.speed = 0;
                        b.goal = BodyGoal::Idle;
                    }
                }
                // Each crossed 1000 milli-block boundary moves the origin one block along the guide (x).
                let shift = b.state.pos.div_euclid(1000) - held.pos.div_euclid(1000);
                if shift == 0 { continue; }
                // The world's blocks stay where the body was assembled (as in
                // `prune`), so a target cell inside that footprint is the body's
                // own block and never blocks its way back.
                let back = held.pos.div_euclid(1000);
                let hit = world_hit(b, shift, back, &solid);
                // Another body in the way also refuses the move. A later body
                // still in step with this one (same kind, state and goal) moves
                // the same way this step unless the world refuses its own move,
                // and a body already overlapping this one is not counted, so
                // neither holds it.
                let hit = hit || before.iter().map(|o| (o, false)).chain(after.iter().map(|o| (o, true))).any(|(o, later)| {
                    !(later && o.kind == b.kind && o.state == held && o.goal == goal && !world_hit(o, shift, back, &solid))
                        && boxes_meet(b, o, shift)
                        && !bodies_meet(b, o, 0)
                        && bodies_meet(b, o, shift)
                });
                if hit {
                    b.state = BodyState { speed: 0, ..held };
                    // A refused last block is not an arrival: keep the goal the
                    // arrival check above cleared, so the body tries again.
                    b.goal = goal;
                    b.blocked = true;
                } else {
                    b.origin[0] = b.origin[0].saturating_add(shift);
                    b.blocked = false;
                    advanced.push(b.id);
                }
            }
        }
        self.split_broken();
        // A cell removed by the world: each body that advanced a whole block
        // is checked against its blocks (see `prune`), so a gone block is
        // dropped and loose parts split without the check command. A body with
        // none of its blocks in the world is a record only and is left alone.
        for id in advanced {
            let Some(b) = self.bodies.iter().find(|b| b.id == id) else { continue };
            let home = b.origin[0].saturating_sub(b.state.pos.div_euclid(1000));
            let any = b.cells.iter().any(|c| solid([home.saturating_add(c[0]), b.origin[1].saturating_add(c[1]), b.origin[2].saturating_add(c[2])]));
            if any { self.prune(id, &solid); }
        }
    }

    /// A hinge or slide joint breaks once the body has travelled past its
    /// `limit` (milli-blocks); fixed joints never break. A broken joint is
    /// removed. When the kind sets `detach_on_break`, the cells are flood
    /// filled in index order over face neighbours (not across a joint broken
    /// this step); the first component keeps the id and each other one becomes
    /// a new body with the next id, so `bodies` stays sorted by id. The world
    /// never holds more than `MAX_BODIES`: parts past the cap stay joined.
    fn split_broken(&mut self) {
        let room = MAX_BODIES.saturating_sub(self.bodies.len());
        let next = &mut self.next;
        let mut fresh: Vec<Assembly> = Vec::new();
        for b in &mut self.bodies {
            let travelled = b.state.travelled;
            let mut cut: Vec<(usize, usize)> = Vec::new();
            b.joints.retain(|j| {
                let broke = j.kind != JointKind::Fixed && travelled > j.limit;
                if broke { cut.push((j.a as usize, j.b as usize)); }
                !broke
            });
            if cut.is_empty() || !config_ref(&b.kind).is_some_and(|c| c.detach_on_break) { continue; }
            let n = b.cells.len();
            let mut label = vec![usize::MAX; n];
            let mut count = 0usize;
            for start in 0..n {
                if label[start] != usize::MAX { continue; }
                label[start] = count;
                let mut stack = vec![start];
                while let Some(i) = stack.pop() {
                    for k in 0..n {
                        if label[k] != usize::MAX { continue; }
                        let (p, q) = (b.cells[i], b.cells[k]);
                        let gap: u64 = (0..3).map(|a| u64::from(p[a].abs_diff(q[a]))).sum();
                        if gap == 1 && !cut.contains(&(i, k)) && !cut.contains(&(k, i)) {
                            label[k] = count;
                            stack.push(k);
                        }
                    }
                }
                count += 1;
            }
            // Components past the body cap (or the id range) stay in the first
            // body, as in `prune`, so every body fits the save section.
            let mut extra = count.saturating_sub(1).min(room.saturating_sub(fresh.len()));
            if u32::try_from(extra).ok().and_then(|e| next.checked_add(e)).is_none() { extra = 0; }
            if extra == 0 { continue; }
            for l in &mut label { if *l > extra { *l = 0; } }
            let count = extra + 1;
            // New cell index of each old cell inside its own component.
            let mut seen = vec![0u16; count];
            let slot: Vec<u16> = label.iter().map(|&l| { let s = seen[l]; seen[l] = s.saturating_add(1); s }).collect();
            let part = |comp: usize| -> (Vec<[i32; 3]>, Vec<Joint>) {
                let cells = b.cells.iter().zip(&label).filter(|(_, l)| **l == comp).map(|(c, _)| *c).collect();
                let joints = b.joints.iter()
                    .filter(|j| label.get(j.a as usize) == Some(&comp) && label.get(j.b as usize) == Some(&comp))
                    .map(|j| Joint { a: slot[j.a as usize], b: slot[j.b as usize], ..*j })
                    .collect();
                (cells, joints)
            };
            for comp in 1..count {
                let (cells, joints) = part(comp);
                *next += 1;
                fresh.push(Assembly { id: *next, kind: b.kind.clone(), origin: b.origin, cells, joints, state: b.state, blocked: b.blocked, goal: b.goal });
            }
            let (cells, joints) = part(0);
            b.cells = cells;
            b.joints = joints;
        }
        self.bodies.extend(fresh);
    }

    /// Check one body against the world: cells whose block is gone are
    /// dropped with any joint that used them. The blocks sit where the body
    /// was assembled, so the origin is taken back by the whole blocks moved.
    /// A body left with no cells is removed. When the kind sets
    /// `detach_on_break`, cells no longer face-connected split off as new
    /// bodies with the next ids (first component keeps the id), up to the body
    /// cap. Returns (cells lost, bodies split off), or `None` for an unknown id.
    pub fn prune(&mut self, id: u32, solid: impl Fn([i32; 3]) -> bool) -> Option<(usize, usize)> {
        let at = self.bodies.iter().position(|b| b.id == id)?;
        let room = MAX_BODIES.saturating_sub(self.bodies.len());
        let b = self.bodies.get_mut(at)?;
        let home = b.origin[0].saturating_sub(b.state.pos.div_euclid(1000));
        let keep: Vec<bool> = b.cells.iter()
            .map(|c| solid([home.saturating_add(c[0]), b.origin[1].saturating_add(c[1]), b.origin[2].saturating_add(c[2])]))
            .collect();
        let lost = keep.iter().filter(|k| !**k).count();
        if lost == 0 { return Some((0, 0)); }
        if lost == keep.len() {
            self.bodies.remove(at);
            return Some((lost, 0));
        }
        // New index of each kept cell.
        let mut live = 0u16;
        let moved: Vec<Option<u16>> = keep.iter().map(|k| k.then(|| { let s = live; live = live.saturating_add(1); s })).collect();
        b.joints = b.joints.iter().filter_map(|j| {
            let a = moved.get(j.a as usize).copied().flatten()?;
            let c = moved.get(j.b as usize).copied().flatten()?;
            Some(Joint { a, b: c, ..*j })
        }).collect();
        let mut kept = keep.iter();
        b.cells.retain(|_| kept.next().copied().unwrap_or(false));
        if !config_for(&b.kind).is_some_and(|c| c.detach_on_break) { return Some((lost, 0)); }
        // Label face-connected components in cell index order.
        let n = b.cells.len();
        let mut label = vec![usize::MAX; n];
        let mut count = 0usize;
        for start in 0..n {
            if label[start] != usize::MAX { continue; }
            label[start] = count;
            let mut stack = vec![start];
            while let Some(i) = stack.pop() {
                for k in 0..n {
                    if label[k] != usize::MAX { continue; }
                    let (p, q) = (b.cells[i], b.cells[k]);
                    if (0..3).map(|a| u64::from(p[a].abs_diff(q[a]))).sum::<u64>() == 1 {
                        label[k] = count;
                        stack.push(k);
                    }
                }
            }
            count += 1;
        }
        // Components past the body cap (or the id range) stay in the first body.
        let mut extra = count.saturating_sub(1).min(room);
        if u32::try_from(extra).ok().and_then(|e| self.next.checked_add(e)).is_none() { extra = 0; }
        if extra == 0 { return Some((lost, 0)); }
        for l in &mut label { if *l > extra { *l = 0; } }
        let mut seen = vec![0u16; extra + 1];
        let slot: Vec<u16> = label.iter().map(|&l| { let s = seen[l]; seen[l] = s.saturating_add(1); s }).collect();
        let part = |comp: usize| -> (Vec<[i32; 3]>, Vec<Joint>) {
            let cells = b.cells.iter().zip(&label).filter(|(_, l)| **l == comp).map(|(c, _)| *c).collect();
            let joints = b.joints.iter()
                .filter(|j| label.get(j.a as usize) == Some(&comp) && label.get(j.b as usize) == Some(&comp))
                .map(|j| Joint { a: slot[j.a as usize], b: slot[j.b as usize], ..*j })
                .collect();
            (cells, joints)
        };
        let mut fresh: Vec<Assembly> = Vec::new();
        for comp in 1..=extra {
            let (cells, joints) = part(comp);
            self.next += 1;
            fresh.push(Assembly { id: self.next, kind: b.kind.clone(), origin: b.origin, cells, joints, state: b.state, blocked: b.blocked, goal: b.goal });
        }
        let (cells, joints) = part(0);
        b.cells = cells;
        b.joints = joints;
        self.bodies.extend(fresh);
        Some((lost, extra))
    }

    /// Check every body against the world in id order (see `prune`). Bodies
    /// split off during the pass are not checked again. Returns (bodies
    /// checked, cells lost, bodies split off).
    pub fn prune_all(&mut self, solid: impl Fn([i32; 3]) -> bool) -> (usize, usize, usize) {
        let ids: Vec<u32> = self.bodies.iter().map(|b| b.id).collect();
        let (mut lost, mut parts) = (0usize, 0usize);
        for id in &ids {
            if let Some((l, p)) = self.prune(*id, &solid) {
                lost = lost.saturating_add(l);
                parts = parts.saturating_add(p);
            }
        }
        (ids.len(), lost, parts)
    }

    /// Bodies holding a blocked fault.
    pub fn blocked_count(&self) -> usize { self.bodies.iter().filter(|b| b.blocked).count() }

    /// Save section: little-endian u32 words. `next`, body count, then per body
    /// id, kind (length, one word per byte), origin, cells, joints, guide state
    /// and the blocked flag. A world with no bodies writes two words.
    /// With `goals` each body record ends with its goal: a tag word and a value word.
    pub fn encode(&self, out: &mut Vec<u8>, goals: bool) {
        let mut put = |v: u32| out.extend_from_slice(&v.to_le_bytes());
        // Records outside the decode bounds are never written.
        let kept: Vec<&Assembly> = self.bodies.iter()
            .filter(|b| !b.kind.is_empty() && b.kind.len() <= MAX_KIND_BYTES && !b.cells.is_empty()
                && b.cells.len() <= MAX_SAVED_CELLS && b.joints.len() <= MAX_SAVED_CELLS)
            .take(MAX_BODIES)
            .collect();
        put(self.next);
        put(kept.len() as u32);
        for b in kept {
            put(b.id);
            put(b.kind.len() as u32);
            for byte in b.kind.bytes() { put(u32::from(byte)); }
            for v in b.origin { put(v as u32); }
            put(b.cells.len() as u32);
            for c in &b.cells { for v in c { put(*v as u32); } }
            put(b.joints.len() as u32);
            for j in &b.joints {
                put(u32::from(j.a));
                put(u32::from(j.b));
                put(match j.kind { JointKind::Fixed => 0, JointKind::Hinge => 1, JointKind::Slide => 2 });
                put(j.limit as u32);
            }
            for v in [b.state.pos, b.state.speed, b.state.travelled] { put(v as u32); }
            put(u32::from(b.blocked));
            if goals {
                let (tag, value) = match b.goal {
                    BodyGoal::Idle => (0, 0),
                    BodyGoal::Thrust(d) => (1, d),
                    BodyGoal::Rail(d) => (2, d),
                    BodyGoal::Target(d) => (3, d),
                    BodyGoal::Path(d) => (4, d),
                };
                put(tag);
                put(value as u32);
            }
        }
    }

    /// Reads the section written by `encode`. Every count is bounded, ids must
    /// ascend and stay at or below `next`, and joints must name cells of their
    /// own body; anything else is refused with the reason. Without `goals`
    /// (a save from before they were stored) each body keeps the drive it had then.
    pub fn decode(next: &mut dyn FnMut() -> Option<u32>, goals: bool) -> Result<Self, &'static str> {
        const SHORT: &str = "Truncated body section";
        let mut word = || next().ok_or(SHORT);
        let counter = word()?;
        let count = word()? as usize;
        if count > MAX_BODIES { return Err("Too many bodies"); }
        let mut bodies: Vec<Assembly> = Vec::with_capacity(count);
        for _ in 0..count {
            let id = word()?;
            if id == 0 || id > counter || bodies.last().is_some_and(|b| b.id >= id) { return Err("Invalid body id"); }
            let len = word()? as usize;
            if len == 0 || len > MAX_KIND_BYTES { return Err("Invalid body kind"); }
            let mut text = Vec::with_capacity(len);
            for _ in 0..len { text.push(u8::try_from(word()?).map_err(|_| "Invalid body kind")?); }
            let kind = String::from_utf8(text).map_err(|_| "Invalid body kind")?;
            let origin = [word()? as i32, word()? as i32, word()? as i32];
            let cell_count = word()? as usize;
            if cell_count == 0 || cell_count > MAX_SAVED_CELLS { return Err("Invalid body cell count"); }
            let mut cells = Vec::with_capacity(cell_count);
            for _ in 0..cell_count { cells.push([word()? as i32, word()? as i32, word()? as i32]); }
            let joint_count = word()? as usize;
            if joint_count > MAX_SAVED_CELLS { return Err("Invalid body joint count"); }
            let mut joints = Vec::with_capacity(joint_count);
            for _ in 0..joint_count {
                let a = u16::try_from(word()?).map_err(|_| "Invalid body joint")?;
                let b = u16::try_from(word()?).map_err(|_| "Invalid body joint")?;
                if usize::from(a) >= cell_count || usize::from(b) >= cell_count { return Err("Invalid body joint"); }
                let kind = match word()? {
                    0 => JointKind::Fixed,
                    1 => JointKind::Hinge,
                    2 => JointKind::Slide,
                    _ => return Err("Invalid body joint"),
                };
                joints.push(Joint { a, b, kind, limit: word()? as i32 });
            }
            let state = BodyState { pos: word()? as i32, speed: word()? as i32, travelled: word()? as i32 };
            let blocked = match word()? { 0 => false, 1 => true, _ => return Err("Invalid body fault flag") };
            let goal = if goals {
                let (tag, value) = (word()?, word()? as i32);
                match tag {
                    0 => BodyGoal::Idle,
                    1 => BodyGoal::Thrust(value),
                    2 => BodyGoal::Rail(value),
                    3 => BodyGoal::Target(value),
                    4 => BodyGoal::Path(value),
                    _ => return Err("Invalid body goal"),
                }
            } else {
                drive_goal(&kind, LEGACY_DEST)
            };
            bodies.push(Assembly { id, kind, origin, cells, joints, state, blocked, goal });
        }
        Ok(Self { bodies, next: counter })
    }
}

/// Fire breath: burns `fuel` with `oxygen` one-for-one per flame unit. Returns
/// the flame strength produced and leaves the unspent remainder. Only
/// bodies that can seek a target (the dragon) may breathe.
pub fn fire_breath(kind: &str, fuel: &mut i32, oxygen: &mut i32, want: i32) -> i32 {
    let can = config_for(kind).is_some_and(|c| c.kind == "dragon" && c.has(BodyCapability::TargetSeek));
    if !can { return 0; }
    let burn = want.max(0).min(*fuel).min(*oxygen);
    *fuel -= burn;
    *oxygen -= burn;
    burn
}

/// Why a launched missile stopped flying. Fuel, guidance and damage fail independently.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MissileFault { None, OutOfFuel, GuidanceLost, Destroyed, Arrived }

/// Saveable missile: body state plus independent fuel, guidance and hull counters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MissileState { pub body: BodyState, pub fuel: i32, pub guided: bool, pub hull: i32 }

impl MissileState {
    pub fn launch(fuel: i32, guided: bool, hull: i32) -> Self {
        Self { body: BodyState::default(), fuel, guided, hull }
    }

    /// One fixed step toward `target`. Fuel runs out -> coasts down (no thrust);
    /// guidance lost -> flies straight along thrust with no seeking; hull gone -> dead.
    pub fn step(&mut self, cfg: &BodyConfig, target: i32) -> MissileFault {
        if self.hull <= 0 { return MissileFault::Destroyed; }
        if self.fuel <= 0 {
            self.body.step(cfg, BodyGoal::Idle);
            return MissileFault::OutOfFuel;
        }
        self.fuel -= 1;
        if !self.guided {
            // Unguided: thrust on a fixed heading far past the target.
            let far = self.body.pos + cfg.range.max(1);
            self.body.step(cfg, BodyGoal::Thrust(far));
            return MissileFault::GuidanceLost;
        }
        if self.body.step(cfg, BodyGoal::Target(target)) { MissileFault::None } else { MissileFault::Arrived }
    }
}
