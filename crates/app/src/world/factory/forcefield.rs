//! Force-field projector (owner system M22). Tuning lives in `assets/forcefield.ron`.
//! A Transmission Tower in the projector mode pays stored energy each fixed tick
//! and publishes one field; a projector that cannot pay is down and blocks nothing.
//! The field table is derived every tick and never saved.
use super::Kind;
use crate::world::World;
use glam::IVec3;
use serde::Deserialize;

/// What a field can let through; anything a field kind does not list is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub(crate) enum Filter {
    Player,
    Item,
    Liquid,
    Gas,
    Heat,
    Beam,
}

#[derive(Clone, Copy, Deserialize)]
enum Shape {
    Sphere,
    Plane,
}

#[derive(Deserialize)]
struct FieldKind {
    #[allow(dead_code)]
    name: String,
    passes: Vec<Filter>,
    shape: Shape,
}

#[derive(Deserialize)]
struct Config {
    mode: u32,
    radius: i32,
    cost_per_tick: u32,
    /// Reserved for the reflection module; not read yet.
    #[allow(dead_code)]
    reflect_pct: u32,
    fields: Vec<FieldKind>,
    /// Blocks whose reactions apply only inside a field that holds heat.
    #[serde(default)]
    gated: Vec<crate::world::BlockId>,
    /// Smoke and steam cells a gas-holding field can hold before it breaches; 0 = never.
    #[serde(default)]
    breach_gas_cells: u32,
}

const RON: &str = include_str!("../../../../../assets/forcefield.ron");
static CONFIG: std::sync::LazyLock<Option<Config>> = std::sync::LazyLock::new(|| {
    ron::from_str::<Config>(RON).ok().filter(|c| c.radius > 0 && c.radius <= 64 && !c.fields.is_empty())
});

/// One projector's field this tick. `radius` is in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Field {
    pub origin: IVec3,
    pub radius: i32,
    pub kind: u8,
    pub up: bool,
    /// Down this tick because it held too much gas, not for lack of power.
    pub breached: bool,
}

/// The row must exist: an unknown system id reads as on.
fn on(world: &World) -> bool {
    crate::world::systems::def("forcefields").is_some() && world.rules.systems.enabled("forcefields")
}

/// One fixed tick: every enabled projector pays or goes down; the table is rebuilt.
pub(super) fn tick(world: &mut World) {
    world.forcefields.clear();
    if !on(world) {
        return;
    }
    let Some(cfg) = CONFIG.as_ref() else { return };
    let radius = cfg.radius.saturating_mul(super::step(world).max(1));
    let mut fields = Vec::new();
    let mut towers: Vec<_> = world.factory.nodes.iter().collect();
    towers.sort_unstable_by_key(|(p, _)| p.to_array());
    for (p, n) in towers {
        if n.kind != Kind::TransmissionTower || n.mode != cfg.mode {
            continue;
        }
        let up = n.enabled && n.energy >= cfg.cost_per_tick;
        fields.push(Field { origin: *p, radius, kind: 0, up, breached: false });
    }
    fields.sort_unstable_by_key(|f| f.origin.to_array());
    // Breach: a field that holds gas goes down for the tick while more than
    // `breach_gas_cells` smoke or steam cells sit inside it. A breached field does
    // not pay. The scan is bounded: larger or later fields are never breached.
    let holds_gas = |kind: u8| cfg.fields.get(usize::from(kind)).is_some_and(|k| !k.passes.contains(&Filter::Gas));
    if cfg.breach_gas_cells > 0 && radius <= BREACH_SCAN_RADIUS {
        for f in fields.iter_mut().filter(|f| f.up && holds_gas(f.kind)).take(BREACH_SCAN_FIELDS) {
            let gas = gas_cells(world, f.origin, radius, cfg.breach_gas_cells);
            f.breached = super::field_emitter::shield_survival(cfg.breach_gas_cells + 1, true, gas).is_none();
            f.up = !f.breached;
        }
    }
    for f in fields.iter().filter(|f| f.up) {
        if let Some(n) = world.factory.nodes.get_mut(&f.origin) {
            n.energy = n.energy.saturating_sub(cfg.cost_per_tick);
        }
    }
    world.forcefields = fields;
}

/// Largest field radius, in cells, the breach scan covers.
const BREACH_SCAN_RADIUS: i32 = 12;
/// Most fields scanned for breach in one tick.
const BREACH_SCAN_FIELDS: usize = 8;

/// Smoke and steam cells in loaded chunks inside the sphere; stops once past `limit`.
fn gas_cells(world: &World, origin: IVec3, radius: i32, limit: u32) -> u32 {
    use crate::world::BlockId as B;
    let r2 = i64::from(radius) * i64::from(radius);
    let mut count = 0u32;
    for y in -radius..=radius {
        for z in -radius..=radius {
            for x in -radius..=radius {
                let d = [x, y, z].map(i64::from);
                if d.iter().map(|v| v * v).sum::<i64>() > r2 {
                    continue;
                }
                if matches!(world.resident_block(origin + IVec3::new(x, y, z)), Some(B::Smoke | B::Steam)) {
                    count += 1;
                    if count > limit {
                        return count;
                    }
                }
            }
        }
    }
    count
}

/// Sets projector status after the machine tick, which writes the wire status.
pub(super) fn mark(world: &mut World) {
    for f in &world.forcefields {
        if let Some(n) = world.factory.nodes.get_mut(&f.origin) {
            n.status = if f.up {
                "Field up"
            } else if f.breached {
                "Field breached"
            } else {
                "Field down"
            };
        }
    }
}

/// Reaction gate: false only when the row or its block needs containment and no up
/// field holds heat at `p`. With the system off nothing is gated, as before it existed.
pub(crate) fn allows(world: &World, p: IVec3, block: crate::world::BlockId, needs_containment: bool) -> bool {
    if !on(world) {
        return true;
    }
    let listed = CONFIG.as_ref().is_some_and(|c| c.gated.contains(&block));
    !(needs_containment || listed) || contained(world, p, Filter::Heat)
}

/// True when a move from `a` to `b` crosses the edge of an up field that holds
/// `what`. No fields (system off, or no powered projector) blocks nothing.
pub(crate) fn blocks(world: &World, a: IVec3, b: IVec3, what: Filter) -> bool {
    if world.forcefields.is_empty() {
        return false;
    }
    let Some(cfg) = CONFIG.as_ref() else { return false };
    let inside = |f: &Field, p: IVec3| {
        let d = (p - f.origin).to_array().map(i64::from);
        let r = i64::from(f.radius);
        match cfg.fields.get(usize::from(f.kind)).map(|k| k.shape) {
            // Wall facing +X: the half-space past the projector, within r on Y and Z.
            Some(Shape::Plane) => d[0] >= 0 && d[1].abs() <= r && d[2].abs() <= r,
            _ => d.iter().map(|v| v * v).sum::<i64>() <= r * r,
        }
    };
    world.forcefields.iter().any(|f| {
        f.up && inside(f, a) != inside(f, b)
            && cfg.fields.get(usize::from(f.kind)).is_some_and(|k| !k.passes.contains(&what))
    })
}

/// Selective collision for the walking body: true when a step from `from` to `to`
/// (feet, in cells) crosses the edge of an up field that holds the player. No
/// fields, or a non-finite position, blocks nothing.
pub(crate) fn stops_player(world: &World, from: glam::DVec3, to: glam::DVec3) -> bool {
    if world.forcefields.is_empty() || !from.is_finite() || !to.is_finite() {
        return false;
    }
    let (a, b) = (from.floor().as_ivec3(), to.floor().as_ivec3());
    if a == b || !blocks(world, a, b, Filter::Player) {
        return false;
    }
    // Access pass: with `field_pass` set in assets/security.ron, a role that rule admits
    // walks through. Unset (the default), every field holds as before.
    let role = world.access_roster.role_of(&engine_net::security::LOCAL_PEER);
    !crate::local_commands::security_table().passes_field(role, &world.access_log)
}

/// True when an up field around `p` does not let `what` through.
pub(crate) fn contained(world: &World, p: IVec3, what: Filter) -> bool {
    let Some(cfg) = CONFIG.as_ref() else { return false };
    world.forcefields.iter().any(|f| {
        let d = (p - f.origin).to_array().map(i64::from);
        f.up && d.iter().map(|v| v * v).sum::<i64>() <= i64::from(f.radius) * i64::from(f.radius)
            && cfg.fields.get(usize::from(f.kind)).is_some_and(|k| !k.passes.contains(&what))
    })
}
