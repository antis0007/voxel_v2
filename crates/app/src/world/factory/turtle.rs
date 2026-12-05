//! Turtle upgrades from assets/turtles.ron: the held tool picks the behaviour.
//! `Turtle::step` is the worker controller: it gates every action through the shared
//! body contract (`world::body::BodyConfig::check_action`) and runs from the held tool alone.
//! The VM (V03 I/O, V02 sandbox) is still missing; scripted control comes later.

#[derive(serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Behaviour {
    Felling,
    Mining,
    Idle,
}

#[derive(serde::Deserialize, Clone, Debug)]
pub struct Upgrade {
    pub tool: String,
    pub behaviour: Behaviour,
    pub step_cost: u32,
}

#[derive(serde::Deserialize, Clone, Debug, Default)]
pub struct Table {
    pub base_cargo_slots: u32,
    pub upgrades: Vec<Upgrade>,
}

const TURTLES_RON: &str = include_str!("../../../../../assets/turtles.ron");
static TABLE: std::sync::LazyLock<Table> = std::sync::LazyLock::new(|| {
    ron::from_str(TURTLES_RON).unwrap_or_else(|error| {
        eprintln!("[assets] turtles.ron refused: {error}");
        Table::default()
    })
});

pub fn table() -> &'static Table {
    &TABLE
}

/// Behaviour and per-step cost for the tool a turtle holds; no tool or an unknown one idles.
pub fn behaviour_for(tool: Option<&str>) -> (Behaviour, u32) {
    tool.and_then(|t| table().upgrades.iter().find(|u| u.tool == t))
        .map_or((Behaviour::Idle, 0), |u| (u.behaviour, u.step_cost))
}

/// Most log blocks one felling step may collect.
pub const FELL_PER_STEP: usize = 8;

/// Blocks around a turtle. Block id 0 is air.
pub trait TurtleWorld {
    fn block(&self, at: [i32; 3]) -> u16;
    fn is_log(&self, block: u16) -> bool;
    fn clear(&mut self, at: [i32; 3]);
}

/// Saveable turtle state; missing fields load as defaults.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct Turtle {
    pub body: u32,
    pub tool: Option<String>,
    pub cargo: Vec<u16>,
    pub energy: u32,
    pub pos: [i32; 3],
    pub facing: [i32; 3],
}

impl Default for Turtle {
    fn default() -> Self {
        Self { body: 0, tool: None, cargo: Vec::new(), energy: 0, pos: [0; 3], facing: [1, 0, 0] }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurtleStep { Moved, Took(usize) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurtleFault { NoEnergy, CargoFull, Blocked, Rejected(crate::world::body::ActionReject) }

fn allow(cfg: &crate::world::body::BodyConfig, action: crate::world::body::BodyAction) -> Result<(), TurtleFault> {
    match cfg.check_action(action) {
        crate::world::body::ActionCheck::Allowed => Ok(()),
        crate::world::body::ActionCheck::Rejected(why) => Err(TurtleFault::Rejected(why)),
    }
}

fn offset(a: [i32; 3], b: [i32; 3]) -> [i32; 3] {
    [a[0].saturating_add(b[0]), a[1].saturating_add(b[1]), a[2].saturating_add(b[2])]
}

impl Turtle {
    pub fn cargo_cap(&self) -> usize { table().base_cargo_slots as usize }

    /// Connected logs from `start`, fixed neighbour order, at most `FELL_PER_STEP`.
    fn fell_set(world: &impl TurtleWorld, start: [i32; 3]) -> Vec<[i32; 3]> {
        const NEIGHBOURS: [[i32; 3]; 6] = [[0, 1, 0], [1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1], [0, -1, 0]];
        let mut found = vec![start];
        let mut next = 0;
        while next < found.len() && found.len() < FELL_PER_STEP {
            let at = found[next];
            next += 1;
            for d in NEIGHBOURS {
                let p = offset(at, d);
                let b = world.block(p);
                if b != 0 && world.is_log(b) && !found.contains(&p) && found.len() < FELL_PER_STEP {
                    found.push(p);
                }
            }
        }
        found
    }

    /// One deterministic step driven by the held tool. All checks run before any
    /// mutation, so a fault leaves the world, cargo, energy and position unchanged.
    pub fn step(&mut self, cfg: &crate::world::body::BodyConfig, world: &mut impl TurtleWorld) -> Result<TurtleStep, TurtleFault> {
        use crate::world::body::BodyAction;
        let (behaviour, cost) = behaviour_for(self.tool.as_deref());
        if self.energy < cost { return Err(TurtleFault::NoEnergy); }
        let ahead = offset(self.pos, self.facing);
        let block = world.block(ahead);
        let taken = match behaviour {
            Behaviour::Felling if block != 0 && world.is_log(block) => Self::fell_set(world, ahead),
            Behaviour::Mining if block != 0 => vec![ahead],
            _ => Vec::new(),
        };
        if taken.is_empty() {
            allow(cfg, BodyAction::Move)?;
            if block != 0 { return Err(TurtleFault::Blocked); }
            self.energy -= cost;
            self.pos = ahead;
            return Ok(TurtleStep::Moved);
        }
        allow(cfg, BodyAction::UseTool)?;
        allow(cfg, BodyAction::Store)?;
        let free = self.cargo_cap().saturating_sub(self.cargo.len());
        if free == 0 { return Err(TurtleFault::CargoFull); }
        let n = taken.len().min(free);
        for &at in &taken[..n] {
            self.cargo.push(world.block(at));
            world.clear(at);
        }
        self.energy -= cost;
        Ok(TurtleStep::Took(n))
    }
}
