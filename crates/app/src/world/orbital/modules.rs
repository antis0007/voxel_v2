//! Modular station graph: modules joined at docking ports, pressure drains per module.
//! Startup switch `VOXEL_MODULAR_STATIONS=1` loads `assets/station_modules.ron`
//! and steps it every `divider` fixed steps; off keeps the old per-step path.
//! Session-only state, nothing saved.

const STATION_MODULES_RON: &str = include_str!("../../../../../assets/station_modules.ron");

/// Startup switch for the sample station graph; default off.
pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("VOXEL_MODULAR_STATIONS").as_deref() == Ok("1"))
}

/// `assets/station_modules.ron`: one graph plus its pressure step parameters.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct Config {
    pub leak: u16,
    pub divider: u32,
    pub graph: StationGraph,
}

pub fn load() -> Result<Config, String> {
    let config: Config = ron::from_str(STATION_MODULES_RON).map_err(|e| format!("station_modules.ron: {e}"))?;
    if config.divider == 0 {
        return Err("station_modules.ron: divider must be at least 1".into());
    }
    Ok(config)
}

/// Session runner: loads once, counts fixed steps, steps pressure on the divider.
#[derive(Default)]
pub struct Run {
    tried: bool,
    leak: u16,
    divider: u32,
    steps: u32,
    pub error: Option<String>,
}

impl Run {
    /// Loads `assets/station_modules.ron` once when the startup switch is on.
    pub fn ensure_loaded(&mut self, graph: &mut StationGraph) {
        if !enabled() || self.tried {
            return;
        }
        self.tried = true;
        match load() {
            Ok(c) => {
                self.leak = c.leak;
                self.divider = c.divider;
                *graph = c.graph;
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// One fixed step. Returns false when the switch is off so the caller keeps
    /// its old path.
    pub fn fixed_step(&mut self, graph: &mut StationGraph) -> bool {
        if !enabled() {
            return false;
        }
        self.ensure_loaded(graph);
        if self.divider == 0 {
            return true;
        }
        self.steps = self.steps.wrapping_add(1);
        if self.steps % self.divider == 0 {
            graph.tick_pressure(self.leak);
        }
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum JointState {
    Open,
    Sealed,
    Locked,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct StationModule {
    pub id: u32,
    pub body: u32,
    pub kind: String,
    pub hull: u16,
    pub pressure: u16,
    pub powered: bool,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DockJoint {
    pub a: u32,
    pub port_a: u8,
    pub b: u32,
    pub port_b: u8,
    pub state: JointState,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct StationGraph {
    pub modules: Vec<StationModule>,
    pub joints: Vec<DockJoint>,
}

impl StationGraph {
    pub fn lowest_pressure(&self) -> Option<u16> {
        self.modules.iter().map(|m| m.pressure).min()
    }

    fn port_used(&self, m: u32, p: u8) -> bool {
        self.joints.iter().any(|j| (j.a == m && j.port_a == p) || (j.b == m && j.port_b == p))
    }

    pub fn joint_count(&self) -> usize {
        self.joints.len()
    }

    /// Joins two modules at free ports; false if unknown, same module or port taken.
    pub fn dock(&mut self, a: u32, port_a: u8, b: u32, port_b: u8) -> bool {
        let known = |id| self.modules.iter().any(|m| m.id == id);
        if a == b || !known(a) || !known(b) || self.port_used(a, port_a) || self.port_used(b, port_b) {
            return false;
        }
        self.joints.push(DockJoint { a, port_a, b, port_b, state: JointState::Open });
        true
    }

    pub fn undock(&mut self, a: u32, b: u32) -> bool {
        let n = self.joints.len();
        self.joints.retain(|j| !((j.a == a && j.b == b) || (j.a == b && j.b == a)));
        self.joints.len() != n
    }

    /// Seals every open joint touching a zero-hull module; returns how many changed.
    pub fn seal_leaks(&mut self) -> usize {
        let leaking: Vec<u32> = self.modules.iter().filter(|m| m.hull == 0).map(|m| m.id).collect();
        let mut sealed = 0;
        for j in &mut self.joints {
            if j.state == JointState::Open && (leaking.contains(&j.a) || leaking.contains(&j.b)) {
                j.state = JointState::Sealed;
                sealed += 1;
            }
        }
        sealed
    }

    /// One fixed step: modules with zero hull leak; open joints equalize pressure.
    pub fn tick_pressure(&mut self, leak: u16) {
        for m in &mut self.modules {
            if m.hull == 0 {
                m.pressure = m.pressure.saturating_sub(leak);
            }
        }
        for j in &self.joints {
            if j.state != JointState::Open {
                continue;
            }
            let (Some(ia), Some(ib)) = (
                self.modules.iter().position(|m| m.id == j.a),
                self.modules.iter().position(|m| m.id == j.b),
            ) else {
                continue;
            };
            let (pa, pb) = (self.modules[ia].pressure, self.modules[ib].pressure);
            let mid = ((pa as u32 + pb as u32) / 2) as u16;
            self.modules[ia].pressure = if pa > mid { pa - ((pa - mid) + 1) / 2 } else { pa + (mid - pa) / 2 };
            self.modules[ib].pressure = if pb > mid { pb - ((pb - mid) + 1) / 2 } else { pb + (mid - pb) / 2 };
        }
    }
}
