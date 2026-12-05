//! Kinetic junction solver: a gearbox routes rotational power from its input
//! face to the output faces its orientation enables. Pure and fixed-step;
//! ratios and stress limits are supplied by the caller (from assets data).
//! Not yet wired to a machine kind, persistence or UI.

/// Face index into `super::DIRS`.
pub type Face = usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Delivered,
    /// No output face is enabled or connected.
    Disconnected,
    /// Input exceeds the stress limit; nothing moves.
    Overloaded,
}

#[derive(Clone, Copy, Debug)]
pub struct Junction {
    pub input: Face,
    /// Bit per face: outputs enabled by the orientation.
    pub outputs: u8,
    /// Output speed = input speed * num / den.
    pub ratio_num: u32,
    pub ratio_den: u32,
    pub stress_limit: u32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Routed {
    /// Torque units delivered per face (split evenly, remainder to lowest face).
    pub per_face: [u32; 6],
    pub speed: u32,
    pub lost: u32,
}

/// Shaft network state, rebuilt each step (never saved).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShaftNet {
    pub speed: u32,
    pub load: u32,
    pub capacity: u32,
    pub status: Status,
}

/// Sum the machine loads a shaft network feeds; overload when the sum exceeds
/// the weakest shaft's capacity (that shaft breaks), disconnected with no loads.
pub fn shaft_step(speed: u32, loads: &[u32], shaft_limits: &[u32]) -> ShaftNet {
    let load: u32 = loads.iter().sum();
    let capacity = shaft_limits.iter().copied().min().unwrap_or(0);
    let status = if shaft_limits.is_empty() || loads.is_empty() {
        Status::Disconnected
    } else if load > capacity {
        Status::Overloaded
    } else {
        Status::Delivered
    };
    ShaftNet { speed: if status == Status::Delivered { speed } else { 0 }, load, capacity, status }
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct MaterialLimit {
    pub material: String,
    pub stress_limit: u32,
    pub broken_into: String,
}

/// Parse the material stress table (assets/kinetic.ron).
pub fn parse_limits(text: &str) -> Result<Vec<MaterialLimit>, String> {
    ron::from_str(text).map_err(|e| format!("assets/kinetic.ron: {e}"))
}

pub fn limit_for<'a>(table: &'a [MaterialLimit], material: &str) -> Option<&'a MaterialLimit> {
    table.iter().find(|row| row.material == material)
}

/// Fixed-step overload step: when input exceeds the material limit the part
/// breaks (`true`) and all torque is lost; otherwise routes normally.
pub fn solve_material(
    j: &Junction,
    limit: &MaterialLimit,
    torque: u32,
    speed: u32,
    connected: u8,
) -> (Status, Routed, bool) {
    let j = Junction { stress_limit: limit.stress_limit, ..*j };
    let (status, routed) = solve(&j, torque, speed, connected);
    (status, routed, status == Status::Overloaded)
}

/// Shared-network stress: sum `demands` (saturating); over `capacity` the
/// network stalls and delivers nothing, otherwise the total is delivered.
/// Capacity comes from `limit_for(..).stress_limit`.
pub fn network_load(capacity: u32, demands: &[u32]) -> (Status, u32) {
    let total = demands.iter().fold(0u32, |a, &d| a.saturating_add(d));
    if total > capacity {
        (Status::Overloaded, 0)
    } else {
        (Status::Delivered, total)
    }
}

/// Flywheel energy buffer. Stored energy = mass * speed^2 / 2 (integer, gameplay units).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flywheel {
    pub mass: u32,
    pub speed: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlywheelStep {
    Ok,
    /// Speed passed the material limit: the wheel breaks and its energy is lost.
    Burst,
}

impl Flywheel {
    pub fn energy(&self) -> u64 {
        u64::from(self.mass) * u64::from(self.speed) * u64::from(self.speed) / 2
    }

    /// Fixed-step: add `input` energy (charge) or draw up to `demand` (discharge).
    /// Returns (step result, energy delivered to the destination). Overspeed past
    /// `limit.stress_limit` bursts the wheel; speed zeroes and nothing is delivered.
    pub fn tick(&mut self, input: u64, demand: u64, limit: &MaterialLimit) -> (FlywheelStep, u64) {
        if self.mass == 0 {
            return (FlywheelStep::Ok, 0);
        }
        let mut e = self.energy() + input;
        let give = demand.min(e);
        e -= give;
        let speed = ((2 * e / u64::from(self.mass)) as f64).sqrt() as u32;
        if speed > limit.stress_limit {
            self.speed = 0;
            return (FlywheelStep::Burst, 0);
        }
        self.speed = speed;
        (FlywheelStep::Ok, give)
    }
}

/// Route `torque` at `speed`. `connected` marks faces with an accepting neighbour.
/// Invariant: sum(per_face) + lost == torque on Delivered; all lost otherwise.
pub fn solve(j: &Junction, torque: u32, speed: u32, connected: u8) -> (Status, Routed) {
    let mut out = Routed { lost: torque, ..Routed::default() };
    if torque > j.stress_limit {
        return (Status::Overloaded, out);
    }
    let live = j.outputs & connected & !(1u8 << j.input);
    let n = live.count_ones();
    if n == 0 || j.ratio_den == 0 {
        return (Status::Disconnected, out);
    }
    let share = torque / n;
    let mut rem = torque - share * n;
    for f in 0..6 {
        if live & (1 << f) != 0 {
            out.per_face[f] = share + rem;
            rem = 0;
        }
    }
    out.speed = (u64::from(speed) * u64::from(j.ratio_num) / u64::from(j.ratio_den)) as u32;
    out.lost = 0;
    (Status::Delivered, out)
}
