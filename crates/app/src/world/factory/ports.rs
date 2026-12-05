//! One connection contract for network compilation, visible conduit arms and UI.
//! Capabilities come from the authored machine catalogue and process emissions.
//! This is derived data; saved inventories, charge and pipe traffic keep their owners.
use super::Kind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Domain { Items, Power, Fluid, Gas, Signal, Mana, Essentia }

impl Domain {
    pub const ALL: [Self; 4] = [Self::Items, Self::Power, Self::Fluid, Self::Gas];
    /// Every typed edge a conduit cell may expose, including adapters whose
    /// solvers stay with their own owners.
    pub const TYPED: [Self; 7] = [Self::Items, Self::Power, Self::Fluid, Self::Gas, Self::Signal, Self::Mana, Self::Essentia];
    pub fn name(self) -> &'static str {
        match self {
            Self::Items => "Items", Self::Power => "Power", Self::Fluid => "Fluid", Self::Gas => "Gas",
            Self::Signal => "Signal", Self::Mana => "Mana", Self::Essentia => "Essentia",
        }
    }
}

/// Node-level edge adapter: the Mana edge is a mana font (`power::mana_pool`).
/// Signal has no node owner yet, so it reports false. Storage stays with owners.
pub fn node_supports(node: &super::Node, domain: Domain) -> bool {
    match domain {
        Domain::Mana => super::power::mana_pool(node).is_some(),
        Domain::Signal => {
            use engine_chip::firmware::Task;
            [Task::FillBand, Task::StockBand, Task::HeatGuard].into_iter().any(|t| super::chips::fits(t, node))
        }
        Domain::Essentia => false,
        _ => supports(node.kind, domain),
    }
}

/// Typed edges a node exposes now, in `Domain::TYPED` order.
pub fn node_edges(node: &super::Node) -> Vec<Domain> {
    Domain::TYPED.into_iter().filter(|d| node_supports(node, *d)).collect()
}

/// Appearance of a conduit's transfer channel. Presentation only: every look
/// is carried by the same typed network solver; none adds a transport path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelLook { Solid, Beam }

/// Beam look is opt-in per endpoint; the default keeps current art.
pub fn channel_look(kind: Kind, beam: bool) -> ChannelLook {
    if beam && conduit(kind).is_some() { ChannelLook::Beam } else { ChannelLook::Solid }
}

pub fn conduit(kind: Kind) -> Option<Domain> {
    match kind {
        Kind::Pipe => Some(Domain::Items),
        Kind::Cable | Kind::TransmissionTower | Kind::SteelTransmissionTower | Kind::ResonantTransmissionTower => Some(Domain::Power),
        Kind::FluidPipe => Some(Domain::Fluid),
        Kind::ExhaustDuct => Some(Domain::Gas),
        _ => None,
    }
}

pub fn supports(kind: Kind, domain: Domain) -> bool {
    static MASKS: std::sync::OnceLock<[u8; Kind::COUNT]> = std::sync::OnceLock::new();
    let masks = MASKS.get_or_init(|| std::array::from_fn(|index| {
        let kind = Kind::ALL[index];
        if let Some(domain) = conduit(kind) { return 1 << domain as u8; }
        if kind.structural() { return 0; }
        let mut mask = 1 << Domain::Items as u8;
        if kind.powered() || kind.stores_power() || kind.generator() { mask |= 1 << Domain::Power as u8; }
        if kind.water_port() { mask |= 1 << Domain::Fluid as u8; }
        if super::industry::port(kind) { mask |= 1 << Domain::Gas as u8; }
        mask
    }));
    masks[kind as usize] & (1 << domain as u8) != 0
}

pub fn accepts(connector: Kind, endpoint: Kind) -> bool {
    conduit(connector).is_some_and(|domain| supports(endpoint, domain))
}

pub fn names(kind: Kind) -> String {
    Domain::ALL.into_iter().filter(|d| supports(kind, *d)).map(Domain::name).collect::<Vec<_>>().join(" · ")
}

/// Connection names for a live node, including adapter edges such as mana.
pub fn node_names(node: &super::Node) -> String {
    let text = node_edges(node).into_iter().map(Domain::name).collect::<Vec<_>>().join(" · ");
    match conduit(node.kind) {
        Some(carried) => format!("{text} (carries {})", carried.name()),
        None if text.is_empty() => "None".to_string(),
        None => text,
    }
}

/// Variable-driven transfer predicate. One shared evaluator over named
/// integer variables; unset variables read as 0. Pure and deterministic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expr {
    Const(i64),
    Var(String),
    Not(Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Eq(Box<Expr>, Box<Expr>),
    Lt(Box<Expr>, Box<Expr>),
    Add(Box<Expr>, Box<Expr>),
    Sub(Box<Expr>, Box<Expr>),
    Mul(Box<Expr>, Box<Expr>),
}

/// Named integer variable store a logic programmer computes on.
/// Bounded: at most `MAX_VARS` names; ordered so iteration is deterministic.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VarStore {
    vars: std::collections::BTreeMap<String, i64>,
}

impl VarStore {
    pub const MAX_VARS: usize = 64;

    pub fn get(&self, name: &str) -> i64 {
        self.vars.get(name).copied().unwrap_or(0)
    }

    /// Returns false when the store is full and the name is new.
    pub fn set(&mut self, name: &str, value: i64) -> bool {
        if !self.vars.contains_key(name) && self.vars.len() >= Self::MAX_VARS {
            return false;
        }
        self.vars.insert(name.to_string(), value);
        true
    }

    /// Evaluate `expr` over the store and store the result under `target`.
    pub fn compute(&mut self, target: &str, expr: &Expr) -> bool {
        let v = expr.eval(&|n| self.get(n));
        self.set(target, v)
    }
}

impl Expr {
    pub fn eval(&self, var: &dyn Fn(&str) -> i64) -> i64 {
        let b = |v: bool| i64::from(v);
        match self {
            Self::Const(c) => *c,
            Self::Var(n) => var(n),
            Self::Not(a) => b(a.eval(var) == 0),
            Self::And(a, c) => b(a.eval(var) != 0 && c.eval(var) != 0),
            Self::Or(a, c) => b(a.eval(var) != 0 || c.eval(var) != 0),
            Self::Eq(a, c) => b(a.eval(var) == c.eval(var)),
            Self::Lt(a, c) => b(a.eval(var) < c.eval(var)),
            Self::Add(a, c) => a.eval(var).saturating_add(c.eval(var)),
            Self::Sub(a, c) => a.eval(var).saturating_sub(c.eval(var)),
            Self::Mul(a, c) => a.eval(var).saturating_mul(c.eval(var)),
        }
    }
}

/// Parse `a`, `a op b` (op: + - * < ==) where each side is an integer or a name.
pub fn parse_expr(text: &str) -> Option<Expr> {
    let atom = |s: &str| -> Option<Expr> {
        let s = s.trim();
        if let Ok(c) = s.parse::<i64>() {
            return Some(Expr::Const(c));
        }
        (!s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
            .then(|| Expr::Var(s.to_string()))
    };
    for op in ["==", "<", "+", "-", "*"] {
        if let Some((l, r)) = text.split_once(op) {
            let (l, r) = (Box::new(atom(l)?), Box::new(atom(r)?));
            return Some(match op {
                "==" => Expr::Eq(l, r),
                "<" => Expr::Lt(l, r),
                "+" => Expr::Add(l, r),
                "-" => Expr::Sub(l, r),
                _ => Expr::Mul(l, r),
            });
        }
    }
    atom(text)
}

/// Bounded script: one `set name = expr` per line, at most `max_lines` run.
/// Returns the number of statements executed, or the 1-based bad line.
pub fn run_script(store: &mut VarStore, text: &str, max_lines: usize) -> Result<usize, usize> {
    let mut ran = 0;
    for (i, line) in text.lines().map(str::trim).filter(|l| !l.is_empty()).enumerate() {
        if ran >= max_lines {
            break;
        }
        let parsed = line
            .strip_prefix("set ")
            .and_then(|r| r.split_once('='))
            .and_then(|(n, e)| Some((n.trim(), parse_expr(e)?)));
        let Some((name, expr)) = parsed else { return Err(i + 1) };
        if !store.compute(name, &expr) {
            return Err(i + 1);
        }
        ran += 1;
    }
    Ok(ran)
}

/// Bounded world action a writer script requests; the caller applies it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    SetBlock { pos: [i64; 3], block: i64 },
    MoveItems { item: String, count: i64 },
}

/// Parse `act setblock x y z id` / `act move name count` lines (operands are
/// integers or variables) into at most `max_actions` requests. Err = bad line.
pub fn script_actions(store: &VarStore, text: &str, max_actions: usize) -> Result<Vec<Action>, usize> {
    let mut out = Vec::new();
    for (i, line) in text.lines().map(str::trim).filter(|l| !l.is_empty()).enumerate() {
        let Some(rest) = line.strip_prefix("act ") else { continue };
        if out.len() >= max_actions {
            break;
        }
        let v = |s: &str| parse_expr(s).map(|e| e.eval(&|n| store.get(n)));
        let w: Vec<&str> = rest.split_whitespace().collect();
        let action = match w.as_slice() {
            ["setblock", x, y, z, b] => match (v(x), v(y), v(z), v(b)) {
                (Some(x), Some(y), Some(z), Some(b)) => Some(Action::SetBlock { pos: [x, y, z], block: b }),
                _ => None,
            },
            ["move", name, n] => v(n).map(|count| Action::MoveItems { item: (*name).to_string(), count }),
            _ => None,
        };
        out.push(action.ok_or(i + 1)?);
    }
    Ok(out)
}

/// Transfer gate: `None` allows; a false predicate refuses with a reason.
pub fn transfer_allowed(pred: Option<&Expr>, var: &dyn Fn(&str) -> i64) -> Result<(), &'static str> {
    match pred {
        Some(e) if e.eval(var) == 0 => Err("Condition not met"),
        _ => Ok(()),
    }
}
