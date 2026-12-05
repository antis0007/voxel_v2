//! Pure bounded expression IR for readers: a query pulls a world value into a
//! network variable. No world access; the caller supplies the snapshot.
#![allow(dead_code)]

pub const MAX_DEPTH: u8 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op { Add, Sub, Mul, Lt, Eq, And, Or }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expr {
    Int(i32),
    Var(u8),
    Query(u8, Box<Expr>, Box<Expr>),
    Bin(Op, Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stmt {
    Set(u8, Expr),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    /// Action id from `assets/script_limits.ron` and its three arguments.
    Act(u8, [Expr; 3]),
    Yield,
}

/// Evaluate with saturating math; `query(id, a, b)` reads the snapshot.
pub fn eval(e: &Expr, vars: &[i32], query: &dyn Fn(u8, i32, i32) -> i32, depth: u8) -> i32 {
    if depth > MAX_DEPTH {
        return 0;
    }
    let d = depth + 1;
    match e {
        Expr::Int(v) => *v,
        Expr::Var(i) => vars.get(usize::from(*i)).copied().unwrap_or(0),
        Expr::Query(id, a, b) => query(*id, eval(a, vars, query, d), eval(b, vars, query, d)),
        Expr::Not(x) => (eval(x, vars, query, d) == 0) as i32,
        Expr::Bin(op, a, b) => {
            let (x, y) = (eval(a, vars, query, d), eval(b, vars, query, d));
            match op {
                Op::Add => x.saturating_add(y),
                Op::Sub => x.saturating_sub(y),
                Op::Mul => x.saturating_mul(y),
                Op::Lt => (x < y) as i32,
                Op::Eq => (x == y) as i32,
                Op::And => (x != 0 && y != 0) as i32,
                Op::Or => (x != 0 || y != 0) as i32,
            }
        }
    }
}

/// Run statements once; returns the number of statements executed (capped).
pub fn run(prog: &[Stmt], vars: &mut [i32], query: &dyn Fn(u8, i32, i32) -> i32, budget: &mut u32) {
    for s in prog {
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        match s {
            Stmt::Set(i, e) => {
                let v = eval(e, vars, query, 0);
                if let Some(slot) = vars.get_mut(usize::from(*i)) {
                    *slot = v;
                }
            }
            Stmt::If(c, t, f) => {
                let branch = if eval(c, vars, query, 0) != 0 { t } else { f };
                run(branch, vars, query, budget);
            }
            // Reader-only path: actions and yields belong to `tick`.
            Stmt::Act(..) | Stmt::Yield => {}
        }
    }
}

// ---- Shared program form, fuel-bounded stepping and the text front end ----

const LIMITS_RON: &str = include_str!("../../../../../assets/script_limits.ron");
static LIMITS: std::sync::LazyLock<Option<Limits>> = std::sync::LazyLock::new(|| ron::from_str(LIMITS_RON).ok());

/// A query or action a program may name; rows live in `assets/script_limits.ron`.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct Call {
    pub id: u8,
    pub name: String,
    pub args: u8,
    #[serde(default)]
    pub cooldown_ticks: u16,
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct Limits {
    pub fuel_per_tick: u32,
    pub max_expr_depth: u8,
    pub max_stmts: u16,
    pub max_actions_per_tick: u8,
    pub max_src_bytes: u16,
    /// Furthest cell offset a query or action may address.
    pub reach_cells: i32,
    /// Most ticks one `/script repeat` run may step; 0 allows single ticks only.
    #[serde(default)]
    pub max_run_ticks: u16,
    /// Most programs `/script install` keeps running at once; 0 allows none.
    #[serde(default)]
    pub max_installed: u8,
    /// Fixed machine steps per program tick for installed programs (0 acts as 1).
    #[serde(default)]
    pub install_period_steps: u16,
    pub queries: Vec<Call>,
    pub actions: Vec<Call>,
}

/// `None` when the table does not parse; every entry point then faults.
pub fn limits() -> Option<&'static Limits> {
    LIMITS.as_ref()
}

pub const VARS: usize = 16;
pub const IR_VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault { Fuel, Depth, Parse, Arith }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub v: u16,
    pub code: Vec<Stmt>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Vm {
    pub vars: [i32; VARS],
    pub pc: u16,
    pub fuel_left: u32,
    pub fault: Option<Fault>,
    /// Ticks left before each action id may be requested again; ids past
    /// `ACTION_SLOTS` have no cooldown.
    pub cooldown: [u16; ACTION_SLOTS],
}

/// Action ids that can carry a cooldown.
pub const ACTION_SLOTS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActionReq {
    pub v: u16,
    pub kind: u8,
    pub a: [i32; 3],
}

/// A program left running at a cell and stepped with the fixed machine tick.
/// Saved whole in the world side file (see `encode`).
#[derive(Clone, Debug)]
pub struct Running {
    pub origin: [i32; 3],
    pub program: Program,
    pub vm: Vm,
    /// Machine steps since the last program tick.
    pub wait: u16,
    /// Program ticks completed without a fault.
    pub ticks: u32,
    /// Block requests made inside reach.
    pub requests: u32,
}

/// Tick-start view of the world; programs never read live state.
pub trait Snapshot {
    fn query(&self, id: u8, a: [i32; 2]) -> i32;
}

fn spend(vm: &mut Vm) -> Result<(), Fault> {
    vm.fuel_left = vm.fuel_left.checked_sub(1).ok_or(Fault::Fuel)?;
    Ok(())
}

fn eval_fuel(vm: &mut Vm, e: &Expr, snap: &dyn Snapshot) -> Result<i32, Fault> {
    spend(vm)?;
    Ok(match e {
        Expr::Int(v) => *v,
        Expr::Var(i) => vm.vars.get(usize::from(*i)).copied().unwrap_or(0),
        Expr::Query(id, a, b) => {
            let args = [eval_fuel(vm, a, snap)?, eval_fuel(vm, b, snap)?];
            snap.query(*id, args)
        }
        Expr::Not(x) => (eval_fuel(vm, x, snap)? == 0) as i32,
        Expr::Bin(op, a, b) => {
            let (x, y) = (eval_fuel(vm, a, snap)?, eval_fuel(vm, b, snap)?);
            match op {
                Op::Add => x.wrapping_add(y),
                Op::Sub => x.wrapping_sub(y),
                Op::Mul => x.wrapping_mul(y),
                Op::Lt => (x < y) as i32,
                Op::Eq => (x == y) as i32,
                Op::And => (x != 0 && y != 0) as i32,
                Op::Or => (x != 0 || y != 0) as i32,
            }
        }
    })
}

/// `Ok(false)` means a yield ended the tick.
fn exec(vm: &mut Vm, stmts: &[Stmt], snap: &dyn Snapshot, out: &mut Vec<ActionReq>, cap: usize) -> Result<bool, Fault> {
    for s in stmts {
        spend(vm)?;
        match s {
            Stmt::Set(i, e) => {
                let v = eval_fuel(vm, e, snap)?;
                if let Some(slot) = vm.vars.get_mut(usize::from(*i)) {
                    *slot = v;
                }
            }
            Stmt::If(c, t, f) => {
                let branch = if eval_fuel(vm, c, snap)? != 0 { t } else { f };
                if !exec(vm, branch, snap, out, cap)? {
                    return Ok(false);
                }
            }
            Stmt::Act(kind, args) => {
                let a = [eval_fuel(vm, &args[0], snap)?, eval_fuel(vm, &args[1], snap)?, eval_fuel(vm, &args[2], snap)?];
                // Requests past the per-tick cap are dropped, in program order.
                // An action still cooling down from an earlier tick is dropped too.
                let ready = vm.cooldown.get(*kind as usize).is_none_or(|left| *left == 0);
                if ready && out.len() < cap {
                    out.push(ActionReq { v: IR_VERSION, kind: *kind, a });
                }
            }
            Stmt::Yield => return Ok(false),
        }
    }
    Ok(true)
}

/// One fixed step: runs from `pc` until a yield, the end of the program (which
/// wraps `pc` to 0) or a fault. A faulted program stays stopped until reset.
/// A yield inside an `if` resumes at the next top-level statement.
pub fn tick(vm: &mut Vm, p: &Program, snap: &dyn Snapshot, out: &mut Vec<ActionReq>) {
    let Some(lim) = limits() else {
        vm.fault = Some(Fault::Parse);
        return;
    };
    if vm.fault.is_some() {
        return;
    }
    vm.fuel_left = lim.fuel_per_tick;
    for left in &mut vm.cooldown {
        *left = left.saturating_sub(1);
    }
    let first = out.len();
    steps(vm, p, snap, out, first + usize::from(lim.max_actions_per_tick));
    // Cooldowns arm at the end of the tick, so one tick may repeat an action
    // up to the per-tick cap; the wait then counts whole ticks.
    for req in out.iter().skip(first) {
        let wait = lim.actions.iter().find(|c| c.id == req.kind).map_or(0, |c| c.cooldown_ticks);
        if let Some(left) = vm.cooldown.get_mut(req.kind as usize) {
            *left = wait;
        }
    }
}

fn steps(vm: &mut Vm, p: &Program, snap: &dyn Snapshot, out: &mut Vec<ActionReq>, cap: usize) {
    while let Some(s) = p.code.get(usize::from(vm.pc)) {
        vm.pc += 1;
        match exec(vm, std::slice::from_ref(s), snap, out, cap) {
            Ok(true) => {}
            Ok(false) => {
                if usize::from(vm.pc) >= p.code.len() {
                    vm.pc = 0;
                }
                return;
            }
            Err(f) => {
                vm.fault = Some(f);
                return;
            }
        }
    }
    vm.pc = 0;
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Tok { Int(i32), Word(String), Sym(char), EqEq }

fn lex(src: &str) -> Result<Vec<Tok>, Fault> {
    let mut out = Vec::new();
    let mut it = src.chars().peekable();
    while let Some(&c) = it.peek() {
        if c.is_whitespace() || c == ';' {
            it.next();
        } else if let Some(d) = c.to_digit(10) {
            let mut n = d as i32;
            it.next();
            while let Some(d) = it.peek().and_then(|c| c.to_digit(10)) {
                n = n.checked_mul(10).and_then(|n| n.checked_add(d as i32)).ok_or(Fault::Parse)?;
                it.next();
            }
            out.push(Tok::Int(n));
        } else if c.is_ascii_alphabetic() || c == '_' {
            let mut w = String::new();
            while let Some(&c) = it.peek().filter(|c| c.is_ascii_alphanumeric() || **c == '_') {
                w.push(c);
                it.next();
            }
            out.push(Tok::Word(w));
        } else if "=+-*<(),".contains(c) {
            it.next();
            if c == '=' && it.peek() == Some(&'=') {
                it.next();
                out.push(Tok::EqEq);
            } else {
                out.push(Tok::Sym(c));
            }
        } else {
            return Err(Fault::Parse);
        }
    }
    Ok(out)
}

const KEYWORDS: [&str; 10] = ["set", "if", "then", "else", "end", "act", "yield", "and", "or", "not"];

struct Parser<'a> {
    toks: Vec<Tok>,
    at: usize,
    vars: Vec<String>,
    stmts: u16,
    lim: &'a Limits,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.at)
    }
    fn word_is(&self, w: &str) -> bool {
        matches!(self.peek(), Some(Tok::Word(x)) if x == w)
    }
    fn eat_word(&mut self, w: &str) -> bool {
        let hit = self.word_is(w);
        self.at += hit as usize;
        hit
    }
    fn eat_sym(&mut self, c: char) -> bool {
        let hit = self.peek() == Some(&Tok::Sym(c));
        self.at += hit as usize;
        hit
    }
    fn need_sym(&mut self, c: char) -> Result<(), Fault> {
        if self.eat_sym(c) { Ok(()) } else { Err(Fault::Parse) }
    }
    fn name(&mut self) -> Result<String, Fault> {
        match self.peek() {
            Some(Tok::Word(w)) if !KEYWORDS.contains(&w.as_str()) => {
                let w = w.clone();
                self.at += 1;
                Ok(w)
            }
            _ => Err(Fault::Parse),
        }
    }
    fn slot(&mut self, name: String) -> Result<u8, Fault> {
        if let Some(i) = self.vars.iter().position(|v| *v == name) {
            return Ok(i as u8);
        }
        if self.vars.len() >= VARS {
            return Err(Fault::Parse);
        }
        self.vars.push(name);
        Ok((self.vars.len() - 1) as u8)
    }
    fn deeper(&self, nest: u8) -> Result<u8, Fault> {
        if nest >= self.lim.max_expr_depth { Err(Fault::Depth) } else { Ok(nest + 1) }
    }
    /// Exactly `want` comma-separated arguments, then the closing bracket.
    fn args(&mut self, want: u8, nest: u8) -> Result<Vec<Expr>, Fault> {
        self.need_sym('(')?;
        let mut out = Vec::new();
        for i in 0..want {
            if i > 0 {
                self.need_sym(',')?;
            }
            out.push(self.expr(nest)?);
        }
        self.need_sym(')')?;
        Ok(out)
    }
    fn block(&mut self, top: bool, nest: u8) -> Result<Vec<Stmt>, Fault> {
        let mut out = Vec::new();
        loop {
            if self.peek().is_none() || self.word_is("end") || self.word_is("else") {
                return if top == self.peek().is_none() { Ok(out) } else { Err(Fault::Parse) };
            }
            self.stmts += 1;
            if self.stmts > self.lim.max_stmts {
                return Err(Fault::Parse);
            }
            out.push(self.stmt(nest)?);
        }
    }
    fn stmt(&mut self, nest: u8) -> Result<Stmt, Fault> {
        if self.eat_word("set") {
            let name = self.name()?;
            let slot = self.slot(name)?;
            self.need_sym('=')?;
            Ok(Stmt::Set(slot, self.expr(0)?))
        } else if self.eat_word("if") {
            let inner = self.deeper(nest)?;
            let cond = self.expr(0)?;
            if !self.eat_word("then") {
                return Err(Fault::Parse);
            }
            let yes = self.block(false, inner)?;
            let no = if self.eat_word("else") { self.block(false, inner)? } else { Vec::new() };
            if self.eat_word("end") { Ok(Stmt::If(cond, yes, no)) } else { Err(Fault::Parse) }
        } else if self.eat_word("act") {
            let name = self.name()?;
            let lim = self.lim;
            let call = lim.actions.iter().find(|c| c.name == name && c.args <= 3).ok_or(Fault::Parse)?;
            let mut it = self.args(call.args, 0)?.into_iter();
            let mut next = || it.next().unwrap_or(Expr::Int(0));
            Ok(Stmt::Act(call.id, [next(), next(), next()]))
        } else if self.eat_word("yield") {
            Ok(Stmt::Yield)
        } else {
            Err(Fault::Parse)
        }
    }
    fn expr(&mut self, nest: u8) -> Result<Expr, Fault> {
        let e = self.binary(0, nest)?;
        if depth(&e) > self.lim.max_expr_depth as u32 { Err(Fault::Depth) } else { Ok(e) }
    }
    /// Precedence climbing: or, and, comparison, sum, product.
    fn binary(&mut self, level: u8, nest: u8) -> Result<Expr, Fault> {
        if level > 4 {
            return self.unary(nest);
        }
        let mut left = self.binary(level + 1, nest)?;
        loop {
            let op = match (level, self.peek()) {
                (0, Some(Tok::Word(w))) if w == "or" => Op::Or,
                (1, Some(Tok::Word(w))) if w == "and" => Op::And,
                (2, Some(Tok::Sym('<'))) => Op::Lt,
                (2, Some(Tok::EqEq)) => Op::Eq,
                (3, Some(Tok::Sym('+'))) => Op::Add,
                (3, Some(Tok::Sym('-'))) => Op::Sub,
                (4, Some(Tok::Sym('*'))) => Op::Mul,
                _ => return Ok(left),
            };
            self.at += 1;
            let right = self.binary(level + 1, nest)?;
            left = Expr::Bin(op, Box::new(left), Box::new(right));
        }
    }
    fn unary(&mut self, nest: u8) -> Result<Expr, Fault> {
        if self.eat_word("not") {
            let inner = self.deeper(nest)?;
            return Ok(Expr::Not(Box::new(self.unary(inner)?)));
        }
        if self.eat_sym('-') {
            let inner = self.deeper(nest)?;
            return Ok(Expr::Bin(Op::Sub, Box::new(Expr::Int(0)), Box::new(self.unary(inner)?)));
        }
        if self.eat_sym('(') {
            let e = self.binary(0, self.deeper(nest)?)?;
            self.need_sym(')')?;
            return Ok(e);
        }
        if let Some(Tok::Int(n)) = self.peek() {
            let n = *n;
            self.at += 1;
            return Ok(Expr::Int(n));
        }
        let name = self.name()?;
        if self.peek() != Some(&Tok::Sym('(')) {
            return Ok(Expr::Var(self.slot(name)?));
        }
        let lim = self.lim;
        let call = lim.queries.iter().find(|c| c.name == name && c.args <= 2).ok_or(Fault::Parse)?;
        let mut it = self.args(call.args, self.deeper(nest)?)?.into_iter();
        let mut next = || Box::new(it.next().unwrap_or(Expr::Int(0)));
        Ok(Expr::Query(call.id, next(), next()))
    }
}

fn depth(e: &Expr) -> u32 {
    1 + match e {
        Expr::Int(_) | Expr::Var(_) => 0,
        Expr::Not(x) => depth(x),
        Expr::Query(_, a, b) | Expr::Bin(_, a, b) => depth(a).max(depth(b)),
    }
}

fn expr_fuel(e: &Expr) -> u32 {
    match e {
        Expr::Int(_) | Expr::Var(_) => 1,
        Expr::Not(x) => expr_fuel(x).saturating_add(1),
        Expr::Query(_, a, b) | Expr::Bin(_, a, b) => expr_fuel(a).saturating_add(expr_fuel(b)).saturating_add(1),
    }
}

fn stmts_fuel(stmts: &[Stmt]) -> u32 {
    stmts.iter().fold(0u32, |sum, s| {
        let cost = match s {
            Stmt::Set(_, e) => expr_fuel(e),
            Stmt::If(c, t, f) => expr_fuel(c).saturating_add(stmts_fuel(t).max(stmts_fuel(f))),
            Stmt::Act(_, args) => args.iter().fold(0u32, |n, e| n.saturating_add(expr_fuel(e))),
            Stmt::Yield => 0,
        };
        sum.saturating_add(cost).saturating_add(1)
    })
}

/// Most fuel one tick of `p` can spend, with the same costs as `tick`: 1 per
/// statement and 1 per expression node, the dearer branch of each `if`. Yields
/// are ignored, so this is an upper bound; a program at or under
/// `fuel_per_tick` can never fault on fuel.
pub fn worst_fuel(p: &Program) -> u32 {
    stmts_fuel(&p.code)
}

/// Text front end: `set x = expr`, `if expr then ... else ... end`,
/// `act name(a, b, c)` and `yield`. The first variable named takes slot 0.
pub fn parse_text(src: &str) -> Result<Program, Fault> {
    let lim = limits().ok_or(Fault::Parse)?;
    if src.len() > usize::from(lim.max_src_bytes) {
        return Err(Fault::Parse);
    }
    let mut p = Parser { toks: lex(src)?, at: 0, vars: Vec::new(), stmts: 0, lim };
    let code = p.block(true, 0)?;
    Ok(Program { v: IR_VERSION, code })
}

/// Binding level of an expression in the text form; higher binds tighter.
fn level(e: &Expr) -> u8 {
    match e {
        Expr::Bin(Op::Or, ..) => 0,
        Expr::Bin(Op::And, ..) => 1,
        Expr::Bin(Op::Lt | Op::Eq, ..) => 2,
        Expr::Bin(Op::Add | Op::Sub, ..) => 3,
        Expr::Bin(Op::Mul, ..) => 4,
        Expr::Int(n) if *n < 0 => 3,
        _ => 5,
    }
}

/// Writes `e`, bracketed when it binds looser than `min`.
fn expr_text(e: &Expr, min: u8, lim: &Limits, out: &mut String) -> Option<()> {
    let own = level(e);
    if own < min {
        out.push('(');
    }
    match e {
        // The text form has no negative literal; these parse back as a subtraction.
        Expr::Int(i32::MIN) => out.push_str("0 - 2147483647 - 1"),
        Expr::Int(n) if *n < 0 => out.push_str(&format!("0 - {}", n.unsigned_abs())),
        Expr::Int(n) => out.push_str(&n.to_string()),
        Expr::Var(slot) => out.push_str(&format!("v{slot}")),
        Expr::Not(x) => {
            out.push_str("not ");
            expr_text(x, 5, lim, out)?;
        }
        Expr::Query(id, a, b) => {
            let call = lim.queries.iter().find(|c| c.id == *id)?;
            out.push_str(&call.name);
            out.push('(');
            for (i, arg) in [a, b].into_iter().take(usize::from(call.args)).enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                expr_text(arg, 0, lim, out)?;
            }
            out.push(')');
        }
        Expr::Bin(op, a, b) => {
            // Operators group to the left, so the right side needs brackets at its own level.
            expr_text(a, own, lim, out)?;
            out.push_str(match op {
                Op::Add => " + ",
                Op::Sub => " - ",
                Op::Mul => " * ",
                Op::Lt => " < ",
                Op::Eq => " == ",
                Op::And => " and ",
                Op::Or => " or ",
            });
            expr_text(b, own + 1, lim, out)?;
        }
    }
    if own < min {
        out.push(')');
    }
    Some(())
}

fn stmts_text(stmts: &[Stmt], lim: &Limits, out: &mut String) -> Option<()> {
    for s in stmts {
        if !out.is_empty() {
            out.push(' ');
        }
        match s {
            Stmt::Set(slot, e) => {
                out.push_str(&format!("set v{slot} = "));
                expr_text(e, 0, lim, out)?;
            }
            Stmt::If(cond, yes, no) => {
                out.push_str("if ");
                expr_text(cond, 0, lim, out)?;
                out.push_str(" then");
                stmts_text(yes, lim, out)?;
                if !no.is_empty() {
                    out.push_str(" else");
                    stmts_text(no, lim, out)?;
                }
                out.push_str(" end");
            }
            Stmt::Act(id, args) => {
                let call = lim.actions.iter().find(|c| c.id == *id)?;
                out.push_str(&format!("act {}(", call.name));
                for (i, arg) in args.iter().take(usize::from(call.args)).enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    expr_text(arg, 0, lim, out)?;
                }
                out.push(')');
            }
            Stmt::Yield => out.push_str("yield"),
        }
    }
    Some(())
}

/// Text form of a program from either front end, for an editor to show. The
/// names are lost in the program form, so variables read `v<slot>`; parsing
/// the result gives a program that behaves the same when slots are first
/// named in ascending order (a negative constant comes back as a subtraction,
/// and deep nesting may exceed the bracket limit). `None` when the program
/// names a query or action the limits table no longer lists.
pub fn to_text(p: &Program) -> Option<String> {
    let lim = limits()?;
    let mut out = String::new();
    stmts_text(&p.code, lim, &mut out)?;
    Some(out)
}

/// Appends the value nodes for `e` and returns the number of the node that
/// holds its value. `next` is the number the next node will get.
fn expr_nodes(e: &Expr, lim: &Limits, next: &mut u32, out: &mut Vec<String>) -> Option<u32> {
    let text = match e {
        // The lexer has no literal this large, so it is built from two nodes.
        Expr::Int(i32::MIN) => {
            let a = expr_nodes(&Expr::Int(-i32::MAX), lim, next, out)?;
            let b = expr_nodes(&Expr::Int(1), lim, next, out)?;
            format!("sub({a}, {b})")
        }
        Expr::Int(n) => format!("int({n})"),
        Expr::Var(slot) => format!("var(v{slot})"),
        Expr::Not(x) => format!("not({})", expr_nodes(x, lim, next, out)?),
        Expr::Query(id, a, b) => {
            let call = lim.queries.iter().find(|c| c.id == *id)?;
            let mut wires = Vec::new();
            for arg in [a, b].into_iter().take(usize::from(call.args)) {
                wires.push(expr_nodes(arg, lim, next, out)?.to_string());
            }
            format!("{}({})", call.name, wires.join(", "))
        }
        Expr::Bin(op, a, b) => {
            let a = expr_nodes(a, lim, next, out)?;
            let b = expr_nodes(b, lim, next, out)?;
            let name = match op {
                Op::Add => "add",
                Op::Sub => "sub",
                Op::Mul => "mul",
                Op::Lt => "lt",
                Op::Eq => "eq",
                Op::And => "and",
                Op::Or => "or",
            };
            format!("{name}({a}, {b})")
        }
    };
    out.push(text);
    *next += 1;
    Some(*next - 1)
}

fn stmts_nodes(stmts: &[Stmt], lim: &Limits, next: &mut u32, out: &mut Vec<String>) -> Option<()> {
    // A flow node takes a number too, so wires after it stay aligned.
    let mut flow = |text: String, next: &mut u32, out: &mut Vec<String>| {
        out.push(text);
        *next += 1;
    };
    for s in stmts {
        match s {
            Stmt::Set(slot, e) => {
                let a = expr_nodes(e, lim, next, out)?;
                flow(format!("set(v{slot}, {a})"), next, out);
            }
            Stmt::If(cond, yes, no) => {
                let a = expr_nodes(cond, lim, next, out)?;
                flow(format!("if({a})"), next, out);
                stmts_nodes(yes, lim, next, out)?;
                if !no.is_empty() {
                    flow("else()".to_owned(), next, out);
                    stmts_nodes(no, lim, next, out)?;
                }
                flow("end()".to_owned(), next, out);
            }
            Stmt::Act(id, args) => {
                let call = lim.actions.iter().find(|c| c.id == *id)?;
                let used = usize::from(call.args);
                let mut text = format!("act({}", call.name);
                for arg in args.get(..used)? {
                    let a = expr_nodes(arg, lim, next, out)?;
                    text.push_str(&format!(", {a}"));
                }
                text.push(')');
                flow(text, next, out);
            }
            Stmt::Yield => flow("yield()".to_owned(), next, out),
        }
    }
    Some(())
}

/// Node form of a program from either front end: the flat list `parse_nodes`
/// reads, for a node editor to load. Each use of a value gets its own nodes
/// (the program form does not record sharing). Variables read `v<slot>` as in
/// `to_text`, with the same caveat on slot order. `None` when the program
/// names a query or action the limits table no longer lists.
pub fn to_nodes(p: &Program) -> Option<String> {
    let lim = limits()?;
    let (mut next, mut out) = (0, Vec::new());
    stmts_nodes(&p.code, lim, &mut next, &mut out)?;
    Some(out.join(" "))
}

/// World-folder side file for installed programs: a RON list of
/// `(origin, text form)`. No save version; a world with none has no file.
pub const FILE: &str = "scripts.ron";

/// Installed programs as side-file bytes; empty when there is nothing to keep.
/// A program `to_text` cannot write is left out. Variables, the step counter,
/// cooldowns, counters and a fault are kept beside the program and origin.
pub fn encode(scripts: &[Running]) -> Vec<u8> {
    let rows: Vec<Saved> = scripts
        .iter()
        .filter_map(|s| {
            Some(Saved {
                origin: s.origin,
                text: to_text(&s.program)?,
                vars: s.vm.vars.to_vec(),
                pc: s.vm.pc,
                wait: s.wait,
                ticks: s.ticks,
                requests: s.requests,
                cooldown: s.vm.cooldown.to_vec(),
                fault: match s.vm.fault {
                    None => 0,
                    Some(Fault::Fuel) => 1,
                    Some(Fault::Depth) => 2,
                    Some(Fault::Parse) => 3,
                    Some(Fault::Arith) => 4,
                },
            })
        })
        .collect();
    if rows.is_empty() {
        return Vec::new();
    }
    ron::ser::to_string(&rows).map(String::into_bytes).unwrap_or_default()
}

/// One side-file row. Everything after `text` is run state added later; a
/// row without it (or an older `(origin, text)` pair) starts from zero.
#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Saved {
    origin: [i32; 3],
    text: String,
    vars: Vec<i32>,
    pc: u16,
    wait: u16,
    ticks: u32,
    requests: u32,
    cooldown: Vec<u16>,
    /// 0 none, 1 fuel, 2 depth, 3 parse, 4 arithmetic.
    fault: u8,
}

/// Programs from side-file bytes, capped at `max_installed`. A row that no
/// longer parses under the current limits is skipped with a log line. Run
/// state is restored where present; a step counter past the program restarts.
pub fn decode(bytes: &[u8]) -> Result<Vec<Running>, String> {
    let rows: Vec<Saved> = match ron::de::from_bytes::<Vec<Saved>>(bytes) {
        Ok(rows) => rows,
        // Files written before run state was kept hold `(origin, text)` pairs.
        Err(e) => ron::de::from_bytes::<Vec<([i32; 3], String)>>(bytes)
            .map_err(|_| e.to_string())?
            .into_iter()
            .map(|(origin, text)| Saved { origin, text, ..Saved::default() })
            .collect(),
    };
    let max = limits().map_or(0, |l| usize::from(l.max_installed));
    let mut out = Vec::new();
    for row in rows.into_iter().take(max) {
        let origin = row.origin;
        match parse_text(&row.text) {
            Ok(program) => {
                let mut vm = Vm::default();
                if row.vars.len() > vm.vars.len() || row.cooldown.len() > vm.cooldown.len() {
                    eprintln!("[scripts] saved run state at {origin:?} is longer than the machine; extra entries dropped");
                }
                for (slot, v) in vm.vars.iter_mut().zip(&row.vars) {
                    *slot = *v;
                }
                for (slot, v) in vm.cooldown.iter_mut().zip(&row.cooldown) {
                    *slot = *v;
                }
                vm.pc = if usize::from(row.pc) < program.code.len() { row.pc } else { 0 };
                vm.fault = match row.fault {
                    1 => Some(Fault::Fuel),
                    2 => Some(Fault::Depth),
                    3 => Some(Fault::Parse),
                    4 => Some(Fault::Arith),
                    _ => None,
                };
                out.push(Running { origin, program, vm, wait: row.wait, ticks: row.ticks, requests: row.requests });
            }
            Err(f) => eprintln!("[scripts] skipped a saved program at {origin:?}: {f:?}"),
        }
    }
    Ok(out)
}

/// Encodes and decodes `scripts` in memory: `(rows kept, rows whose program
/// and run state came back unchanged)`. Touches no file.
pub fn round_trip(scripts: &[Running]) -> (usize, usize) {
    let bytes = encode(scripts);
    if bytes.is_empty() {
        return (0, 0);
    }
    let back = decode(&bytes).unwrap_or_default();
    let same = back
        .iter()
        .filter(|b| {
            scripts.iter().any(|s| {
                s.origin == b.origin
                    && s.program == b.program
                    && s.vm.vars == b.vm.vars
                    && s.vm.pc == b.vm.pc
                    && s.vm.fault == b.vm.fault
                    && s.vm.cooldown == b.vm.cooldown
                    && (s.wait, s.ticks, s.requests) == (b.wait, b.ticks, b.requests)
            })
        })
        .count();
    (back.len(), same)
}

/// Writes the side file through a temporary; empty bytes remove it.
pub fn save(world_dir: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let path = world_dir.join(FILE);
    if bytes.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let temporary = path.with_extension("ron.tmp");
    std::fs::write(&temporary, bytes)?;
    std::fs::rename(&temporary, &path)
}

/// Installed programs saved in `world_dir`; none when the file is missing or damaged.
pub fn load(world_dir: &std::path::Path) -> Vec<Running> {
    let Ok(bytes) = std::fs::read(world_dir.join(FILE)) else { return Vec::new() };
    decode(&bytes).unwrap_or_else(|e| {
        eprintln!("[scripts] ignored invalid {FILE}: {e}");
        Vec::new()
    })
}

/// Either front end: a source starting with `nodes ` is a node list, anything
/// else is the text form (where `nodes` was never a valid first word).
pub fn parse_front(src: &str) -> Result<Program, Fault> {
    match src.strip_prefix("nodes ") {
        Some(graph) => parse_nodes(graph),
        None => parse_text(src),
    }
}

/// The other view of a source: a node list becomes text and text becomes a
/// node list (with its `nodes ` prefix, so the result parses back through
/// `parse_front`). The flag is true when the result is a node list. Runs
/// nothing; `Fault::Parse` also covers a program the other view cannot name.
pub fn convert(src: &str) -> Result<(bool, String), Fault> {
    let program = parse_front(src)?;
    let to_graph = !src.starts_with("nodes ");
    let out = if to_graph { to_nodes(&program).map(|g| format!("nodes {g}")) } else { to_text(&program) };
    out.map(|s| (to_graph, s)).ok_or(Fault::Parse)
}

/// One node-editor edit: the program with constant node `index` (numbered as
/// in `to_nodes`) holding `value`. The edit goes through the node list, so
/// the result obeys the same limits as any node program. `Fault::Parse` when
/// the node is missing or is not an `int` node, or the value has no literal.
pub fn set_node_int(p: &Program, index: usize, value: i32) -> Result<Program, Fault> {
    let graph = to_nodes(p).ok_or(Fault::Parse)?;
    // Every node ends with `)` and no node holds one inside.
    let mut nodes: Vec<String> = graph.split_inclusive(')').map(|n| n.trim().to_owned()).filter(|n| !n.is_empty()).collect();
    match nodes.get_mut(index) {
        Some(node) if node.starts_with("int(") => *node = format!("int({value})"),
        _ => return Err(Fault::Parse),
    }
    parse_nodes(&nodes.join(" "))
}

/// The two-input value node kinds a node editor can swap between.
pub const NODE_OPS: [&str; 7] = ["add", "sub", "mul", "lt", "eq", "and", "or"];

/// One node-editor edit: the program with two-input node `index` (numbered as
/// in `to_nodes`) changed to kind `op`, keeping both wires. Goes through the
/// node list like `set_node_int`. `Fault::Parse` when the node is missing or
/// is not one of `NODE_OPS`, or `op` is not one of them.
pub fn set_node_op(p: &Program, index: usize, op: &str) -> Result<Program, Fault> {
    if !NODE_OPS.contains(&op) {
        return Err(Fault::Parse);
    }
    let graph = to_nodes(p).ok_or(Fault::Parse)?;
    let mut nodes: Vec<String> = graph.split_inclusive(')').map(|n| n.trim().to_owned()).filter(|n| !n.is_empty()).collect();
    let node = nodes.get_mut(index).ok_or(Fault::Parse)?;
    let (kind, wires) = node.split_once('(').ok_or(Fault::Parse)?;
    if !NODE_OPS.contains(&kind) {
        return Err(Fault::Parse);
    }
    *node = format!("{op}({wires}");
    parse_nodes(&nodes.join(" "))
}

/// One node-editor edit: the program with the two wires of two-input node
/// `index` (numbered as in `to_nodes`) exchanged, keeping its kind. Goes
/// through the node list like `set_node_int`. `Fault::Parse` when the node is
/// missing or is not one of `NODE_OPS`.
pub fn swap_node_inputs(p: &Program, index: usize) -> Result<Program, Fault> {
    let graph = to_nodes(p).ok_or(Fault::Parse)?;
    let mut nodes: Vec<String> = graph.split_inclusive(')').map(|n| n.trim().to_owned()).filter(|n| !n.is_empty()).collect();
    let node = nodes.get_mut(index).ok_or(Fault::Parse)?;
    let (kind, wires) = node.split_once('(').ok_or(Fault::Parse)?;
    if !NODE_OPS.contains(&kind) {
        return Err(Fault::Parse);
    }
    let (a, b) = wires.trim_end_matches(')').split_once(',').ok_or(Fault::Parse)?;
    *node = format!("{kind}({}, {})", b.trim(), a.trim());
    parse_nodes(&nodes.join(" "))
}

/// The value wired from an earlier node, named by its index in the list.
fn wire(p: &mut Parser, values: &[Option<Expr>]) -> Result<Expr, Fault> {
    let Some(Tok::Int(n)) = p.peek() else {
        return Err(Fault::Parse);
    };
    let e = values.get(*n as usize).and_then(|v| v.clone()).ok_or(Fault::Parse)?;
    p.at += 1;
    Ok(e)
}

/// Node front end: the flat list a node editor stores. Nodes are numbered
/// from 0 in order and an input names an earlier value node by its number, so
/// a graph cannot loop. Value nodes: `int(n)`, `var(name)`, `not(a)`,
/// `add|sub|mul|lt|eq|and|or(a, b)` and any query by name. Flow nodes:
/// `set(name, a)`, `act(name, a, b, c)`, `yield()`, `if(a)`, `else()`, `end()`.
/// Emits the same program form and obeys the same limits as the text form.
pub fn parse_nodes(src: &str) -> Result<Program, Fault> {
    let lim = limits().ok_or(Fault::Parse)?;
    if src.len() > usize::from(lim.max_src_bytes) {
        return Err(Fault::Parse);
    }
    let mut p = Parser { toks: lex(src)?, at: 0, vars: Vec::new(), stmts: 0, lim };
    // One entry per node; flow nodes hold `None` so numbers stay aligned.
    let mut values: Vec<Option<Expr>> = Vec::new();
    // Open `if` nodes: condition, then-branch, else-branch once `else` is seen.
    let mut open: Vec<(Expr, Vec<Stmt>, Option<Vec<Stmt>>)> = Vec::new();
    let mut code = Vec::new();
    while let Some(tok) = p.peek() {
        let Tok::Word(kind) = tok.clone() else {
            return Err(Fault::Parse);
        };
        p.at += 1;
        p.need_sym('(')?;
        let (mut value, mut stmt) = (None, None);
        match kind.as_str() {
            "int" => {
                let neg = p.eat_sym('-');
                let Some(Tok::Int(n)) = p.peek() else {
                    return Err(Fault::Parse);
                };
                let n = *n;
                p.at += 1;
                value = Some(Expr::Int(if neg { n.wrapping_neg() } else { n }));
            }
            "var" => {
                let name = p.name()?;
                value = Some(Expr::Var(p.slot(name)?));
            }
            "not" => value = Some(Expr::Not(Box::new(wire(&mut p, &values)?))),
            "set" => {
                let name = p.name()?;
                let slot = p.slot(name)?;
                p.need_sym(',')?;
                stmt = Some(Stmt::Set(slot, wire(&mut p, &values)?));
            }
            "act" => {
                let name = p.name()?;
                let call = lim.actions.iter().find(|c| c.name == name && c.args <= 3).ok_or(Fault::Parse)?;
                let mut args = [Expr::Int(0), Expr::Int(0), Expr::Int(0)];
                for slot in args.iter_mut().take(usize::from(call.args)) {
                    p.need_sym(',')?;
                    *slot = wire(&mut p, &values)?;
                }
                stmt = Some(Stmt::Act(call.id, args));
            }
            "yield" => stmt = Some(Stmt::Yield),
            "if" => {
                if open.len() >= usize::from(lim.max_expr_depth) {
                    return Err(Fault::Depth);
                }
                open.push((wire(&mut p, &values)?, Vec::new(), None));
            }
            "else" => match open.last_mut() {
                Some((_, _, no @ None)) => *no = Some(Vec::new()),
                _ => return Err(Fault::Parse),
            },
            "end" => {
                let (cond, yes, no) = open.pop().ok_or(Fault::Parse)?;
                stmt = Some(Stmt::If(cond, yes, no.unwrap_or_default()));
            }
            other => {
                let op = match other {
                    "add" => Some(Op::Add),
                    "sub" => Some(Op::Sub),
                    "mul" => Some(Op::Mul),
                    "lt" => Some(Op::Lt),
                    "eq" => Some(Op::Eq),
                    "and" => Some(Op::And),
                    "or" => Some(Op::Or),
                    _ => None,
                };
                // A query with fewer than two inputs reads 0 for the rest.
                let inputs = match op {
                    Some(_) => 2,
                    None => lim.queries.iter().find(|c| c.name == other && c.args <= 2).ok_or(Fault::Parse)?.args,
                };
                let mut ab = [Expr::Int(0), Expr::Int(0)];
                for (i, slot) in ab.iter_mut().take(usize::from(inputs)).enumerate() {
                    if i > 0 {
                        p.need_sym(',')?;
                    }
                    *slot = wire(&mut p, &values)?;
                }
                let [a, b] = ab;
                value = Some(match op {
                    Some(op) => Expr::Bin(op, Box::new(a), Box::new(b)),
                    None => {
                        let id = lim.queries.iter().find(|c| c.name == other).map_or(0, |c| c.id);
                        Expr::Query(id, Box::new(a), Box::new(b))
                    }
                });
            }
        }
        p.need_sym(')')?;
        // Wires copy the value they name, so depth is checked per node; that
        // also bounds how large a shared subtree can grow.
        if value.as_ref().is_some_and(|e| depth(e) > lim.max_expr_depth as u32) {
            return Err(Fault::Depth);
        }
        values.push(value);
        if let Some(stmt) = stmt {
            p.stmts += 1;
            if p.stmts > lim.max_stmts {
                return Err(Fault::Parse);
            }
            match open.last_mut() {
                Some((_, yes, no)) => no.as_mut().unwrap_or(yes).push(stmt),
                None => code.push(stmt),
            }
        }
    }
    if !open.is_empty() {
        return Err(Fault::Parse);
    }
    Ok(Program { v: IR_VERSION, code })
}
