//! Programmable drone data: classes, widgets and the charging station, from assets/drones.ron.
//! Pure, deterministic helpers. Each class drives a bodies.ron kind; the request
//! queue and battery live on `world::body::DroneWorker` (V02 VM and V03 UI pending).

#[derive(serde::Deserialize, Clone, Debug)]
pub struct DroneClass {
    pub name: String,
    pub cargo_slots: u32,
    pub battery_capacity: u32,
    pub idle_draw: u32,
    pub max_requests_per_step: u32,
    /// Tool slots a body may hold; drones have none, robots use tool widgets.
    #[serde(default)]
    pub tool_slots: u32,
    /// bodies.ron kind this class drives; rows without it drive `drone`.
    #[serde(default = "default_body")]
    pub body: String,
}

fn default_body() -> String {
    "drone".to_string()
}

/// Whether this class may run the named widget; `needs_tool` widgets (drones.ron) need a tool slot.
pub fn can_run(class: &DroneClass, widget: &str) -> bool {
    class.tool_slots > 0
        || !table().widgets.iter().any(|w| w.needs_tool && w.name == widget)
}

#[derive(serde::Deserialize, Clone, Debug)]
pub struct Widget {
    pub name: String,
    pub cost: u32,
    /// Needs at least one tool slot on the class.
    #[serde(default)]
    pub needs_tool: bool,
}

#[derive(serde::Deserialize, Clone, Debug)]
pub struct Station {
    pub charge_rate: u32,
    pub range: u32,
}

#[derive(serde::Deserialize, Clone, Debug, Default)]
pub struct Table {
    pub drones: Vec<DroneClass>,
    pub widgets: Vec<Widget>,
    pub charging_station: Option<Station>,
    #[serde(default)]
    pub roboport: Option<Roboport>,
}

/// Roboport: charges drones and bounds where logistic/construction jobs may run.
#[derive(serde::Deserialize, Clone, Debug)]
pub struct Roboport {
    pub charge_rate: u32,
    /// Reach in metres, a cube around the roboport.
    pub reach: u32,
    pub roles: Vec<String>,
}

/// Whether a position is inside the roboport cube reach (integer math).
pub fn in_roboport_reach(port: glam::IVec3, pos: glam::IVec3) -> bool {
    let reach = table().roboport.as_ref().map_or(0, |r| r.reach as i32);
    let d = (pos - port).abs();
    d.x <= reach && d.y <= reach && d.z <= reach
}

/// Charge step at a roboport; returns (new charge, drawn). Out of reach adds nothing.
pub fn roboport_charge(
    class: &DroneClass,
    charge: u32,
    port: glam::IVec3,
    pos: glam::IVec3,
) -> (u32, u32) {
    let Some(r) = table().roboport.as_ref() else { return (charge, 0) };
    if !in_roboport_reach(port, pos) {
        return (charge, 0);
    }
    let added = r.charge_rate.min(class.battery_capacity.saturating_sub(charge));
    (charge + added, added)
}

/// Run a job batch for a role at a roboport; refused when the role is unknown,
/// the drone is out of reach or uncharged. Returns (executed, charge left).
pub fn run_role_jobs(
    class: &DroneClass,
    role: &str,
    charge: u32,
    port: glam::IVec3,
    pos: glam::IVec3,
    requests: &[&str],
) -> (u32, u32) {
    let allowed = table().roboport.as_ref().is_some_and(|r| r.roles.iter().any(|x| x == role));
    if !allowed || charge == 0 || !in_roboport_reach(port, pos) {
        return (0, charge);
    }
    run_requests(class, charge, requests)
}

const DRONES_RON: &str = include_str!("../../../../../assets/drones.ron");
static TABLE: std::sync::LazyLock<Table> = std::sync::LazyLock::new(|| {
    ron::from_str(DRONES_RON).unwrap_or_else(|error| {
        eprintln!("[assets] drones.ron refused: {error}");
        Table::default()
    })
});

pub fn table() -> &'static Table {
    &TABLE
}

/// Read-only summary of the loaded classes (optionally one by name) plus widget and station counts.
pub fn class_summary(name: &str) -> serde_json::Value {
    let t = table();
    let classes: Vec<serde_json::Value> = t.drones.iter().filter(|c| name.is_empty() || c.name == name)
        .map(|c| serde_json::json!({"name": c.name, "cargo_slots": c.cargo_slots, "battery_capacity": c.battery_capacity,
            "idle_draw": c.idle_draw, "max_requests_per_step": c.max_requests_per_step, "tool_slots": c.tool_slots, "body": c.body}))
        .collect();
    serde_json::json!({"classes": classes, "class_count": t.drones.len(), "widget_count": t.widgets.len(),
        "widgets": t.widgets.iter().map(|w| serde_json::json!({"name": w.name, "cost": w.cost})).collect::<Vec<_>>(),
        "station_charge_rate": t.charging_station.as_ref().map(|s| s.charge_rate),
        "roboport_reach": t.roboport.as_ref().map(|r| r.reach)})
}

/// Charge after one step at a station: grid draw is the amount actually added.
pub fn charge_step(class: &DroneClass, charge: u32) -> (u32, u32) {
    let rate = table().charging_station.as_ref().map_or(0, |s| s.charge_rate);
    let added = rate.min(class.battery_capacity.saturating_sub(charge));
    (charge + added, added)
}

/// Why a supply request cannot be planned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestRefusal {
    MissingResource { name: String, short: u32 },
    Reserved { name: String, held: u32 },
    NoRoute,
}

/// Plan a delivery: Ok(number of distinct stacks carried) or the named refusal.
pub fn plan_request(
    class: &DroneClass,
    port: glam::IVec3,
    target: glam::IVec3,
    charge: u32,
    wanted: &[(String, u32)],
    available: &[(String, u32)],
    reserved: &[(String, u32)],
) -> Result<u32, RequestRefusal> {
    if charge == 0 || !in_roboport_reach(port, target) {
        return Err(RequestRefusal::NoRoute);
    }
    let get = |l: &[(String, u32)], n: &str| l.iter().filter(|(k, _)| k == n).map(|(_, v)| *v).sum::<u32>();
    for (name, need) in wanted {
        let have = get(available, name);
        let held = get(reserved, name);
        if have.saturating_sub(held) < *need {
            return Err(if have >= *need {
                RequestRefusal::Reserved { name: name.clone(), held }
            } else {
                RequestRefusal::MissingResource { name: name.clone(), short: need - have }
            });
        }
    }
    Ok((wanted.len() as u32).min(class.cargo_slots))
}

/// Run a bounded batch of widget requests by name; returns (executed, charge left).
/// Unknown widgets are dropped; execution stops when charge runs out.
pub fn run_requests(class: &DroneClass, charge: u32, requests: &[&str]) -> (u32, u32) {
    let mut left = charge;
    let mut done = 0;
    for name in requests.iter().take(usize::try_from(class.max_requests_per_step).unwrap_or(usize::MAX)) {
        let Some(widget) = table().widgets.iter().find(|w| w.name == *name) else { continue };
        if !can_run(class, name) {
            continue;
        }
        if widget.cost > left {
            break;
        }
        left -= widget.cost;
        done += 1;
    }
    (done, left)
}
