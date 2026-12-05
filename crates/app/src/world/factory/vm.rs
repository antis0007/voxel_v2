//! Pure bounded stack-bytecode interpreter for programmable blocks. Runs one
//! program per tick against a caller-built snapshot and returns capped action
//! requests. No clocks, no randomness: same input, same output.
//! First user: with the world rule `vm_blocks` on, each service meter runs the
//! display program from assets/vm.ron once per factory tick (`tick_displays`).
//! Display cells, locals and fault are saved in the factory format 29 tail.

pub const VM_ABI: u16 = 1;
pub const MAX_STEPS: u32 = 256;
pub const MAX_STACK: usize = 32;
pub const MAX_LOCALS: usize = 8;
pub const MAX_REQUESTS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
pub enum Op {
    Push(i32),
    Dup,
    Drop,
    Add,
    Sub,
    Mul,
    Lt,
    Eq,
    Not,
    Jz(u16),
    Jmp(u16),
    Load(u8),
    Store(u8),
    Req(u8),
    Halt,
    /// Ends this run and resumes after this op on the next run. The stack is
    /// dropped; locals and the requests made so far are kept.
    Yield,
    /// Indexed snapshot read: pops an index and pushes snapshot slot
    /// `base + index`. An index outside 0..span faults with `BadSlot`.
    LoadAt(u8, u8),
    /// `LoadAt` that never faults on the index: an index below 0 reads
    /// `base`, one at or above span reads `base + span - 1`.
    LoadClamp(u8, u8),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub abi: u16,
    pub code: Vec<Op>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub action: u8,
    pub args: [i32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    Abi,
    Budget,
    StackOverflow,
    StackUnderflow,
    BadJump,
    BadSlot,
    /// Program longer than the table allows.
    CodeSize,
    /// Unknown action, or an argument outside the action's range.
    BadRequest,
    /// Add, Sub or Mul left the i32 range while the table asks for checked math.
    Overflow,
    /// More action requests in one run than the table allows, with strict requests on.
    RequestCap,
}

/// Per-run caps. Each is clamped to its engine constant, so a table can only
/// tighten them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub steps: u32,
    pub stack: usize,
    /// Writable local slots; `Store` past this faults with `BadSlot`.
    pub locals: usize,
    pub requests: usize,
    pub checked: bool,
    /// A request past `requests` faults with `RequestCap` instead of being dropped.
    pub strict_requests: bool,
    /// Spending every instruction with an empty stack ends the run like a
    /// `Yield` (resumes at that instruction next run) instead of `Budget`.
    pub budget_yield: bool,
}

impl Limits {
    /// The engine caps: wrapping math, extra requests dropped.
    pub const ENGINE: Self = Self {
        steps: MAX_STEPS,
        stack: MAX_STACK,
        locals: MAX_LOCALS,
        requests: MAX_REQUESTS,
        checked: false,
        strict_requests: false,
        budget_yield: false,
    };
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Outcome {
    pub requests: Vec<Request>,
    pub fault: Option<Fault>,
    pub steps: u32,
    /// The program stopped at a `Yield`; the next run resumes after it.
    pub yielded: bool,
}

/// Persistent per-block state: locals survive chunk unloads when saved.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Vm {
    pub locals: [i32; MAX_LOCALS],
    /// Resume point left by `Yield`; 0 after a halt, a fault or a finished run.
    pub pc: u16,
}

impl Program {
    /// Load-time check, run once before a program is ever stepped: abi, length
    /// and every static target (jumps, local slots) must be in range.
    pub fn check(&self, table: &Table) -> Result<(), Fault> {
        if self.abi != VM_ABI {
            return Err(Fault::Abi);
        }
        let len = self.code.len();
        if len > usize::from(table.max_code) || len > usize::from(u16::MAX) {
            return Err(Fault::CodeSize);
        }
        for op in &self.code {
            match *op {
                Op::Jz(t) | Op::Jmp(t) if usize::from(t) > len => return Err(Fault::BadJump),
                Op::Store(s) if usize::from(s) >= MAX_LOCALS => return Err(Fault::BadSlot),
                // Strict load: reads outside the snapshot and requests for
                // actions the table does not list are refused before any run,
                // even on a path the program never reaches.
                Op::Load(s) if table.strict_load && usize::from(s) >= SNAPSHOT_LEN => return Err(Fault::BadSlot),
                Op::LoadAt(base, span) | Op::LoadClamp(base, span)
                    if table.strict_load && usize::from(base) + usize::from(span) > SNAPSHOT_LEN =>
                {
                    return Err(Fault::BadSlot);
                }
                Op::Req(a) if table.strict_load && !table.actions.iter().any(|action| action.id == a) => {
                    return Err(Fault::BadRequest);
                }
                _ => {}
            }
        }
        Ok(())
    }
}

impl Vm {
    pub fn run(&mut self, program: &Program, snapshot: &[i32]) -> Outcome {
        self.run_capped(program, snapshot, MAX_STEPS)
    }

    /// `run` with a per-table instruction cap; never above the engine cap.
    pub fn run_capped(&mut self, program: &Program, snapshot: &[i32], max_steps: u32) -> Outcome {
        self.run_with(program, snapshot, max_steps, false)
    }

    /// `run_capped` with a choice of arithmetic: `checked` faults with
    /// `Fault::Overflow` where the default wraps.
    pub fn run_with(&mut self, program: &Program, snapshot: &[i32], max_steps: u32, checked: bool) -> Outcome {
        self.run_limits(program, snapshot, Limits { steps: max_steps, checked, ..Limits::ENGINE })
    }

    /// The interpreter loop under explicit instruction, stack, memory and
    /// action caps. Every other `run*` entry ends here.
    pub fn run_limits(&mut self, program: &Program, snapshot: &[i32], limits: Limits) -> Outcome {
        let max_steps = limits.steps.min(MAX_STEPS);
        let checked = limits.checked;
        let max_stack = limits.stack.min(MAX_STACK);
        let max_locals = limits.locals.min(MAX_LOCALS);
        let max_requests = limits.requests.min(MAX_REQUESTS);
        let mut out = Outcome::default();
        if program.abi != VM_ABI {
            out.fault = Some(Fault::Abi);
            return out;
        }
        let mut stack: Vec<i32> = Vec::with_capacity(MAX_STACK);
        // A run starts where the last `Yield` left it; every other exit restarts at 0.
        let mut pc: usize = usize::from(std::mem::take(&mut self.pc));
        if pc > program.code.len() {
            out.fault = Some(Fault::BadJump);
            return out;
        }
        macro_rules! fail {
            ($f:expr) => {{
                out.fault = Some($f);
                return out;
            }};
        }
        macro_rules! pop {
            () => {
                match stack.pop() {
                    Some(v) => v,
                    None => fail!(Fault::StackUnderflow),
                }
            };
        }
        while pc < program.code.len() {
            if out.steps >= max_steps {
                // Budget yield: only between statements (empty stack), since a
                // yield drops the stack; locals and requests so far are kept.
                if limits.budget_yield && stack.is_empty() {
                    if let Ok(resume) = u16::try_from(pc) {
                        self.pc = resume;
                        out.yielded = true;
                        return out;
                    }
                }
                fail!(Fault::Budget);
            }
            out.steps += 1;
            let op = program.code[pc];
            pc += 1;
            match op {
                Op::Push(v) => {
                    if stack.len() >= max_stack {
                        fail!(Fault::StackOverflow);
                    }
                    stack.push(v);
                }
                Op::Dup => {
                    let v = pop!();
                    if stack.len() + 2 > max_stack {
                        fail!(Fault::StackOverflow);
                    }
                    stack.push(v);
                    stack.push(v);
                }
                Op::Drop => {
                    pop!();
                }
                Op::Add | Op::Sub | Op::Mul | Op::Lt | Op::Eq => {
                    let b = pop!();
                    let a = pop!();
                    if checked {
                        let exact = match op {
                            Op::Add => a.checked_add(b),
                            Op::Sub => a.checked_sub(b),
                            Op::Mul => a.checked_mul(b),
                            _ => Some(0),
                        };
                        if exact.is_none() {
                            fail!(Fault::Overflow);
                        }
                    }
                    stack.push(match op {
                        Op::Add => a.wrapping_add(b),
                        Op::Sub => a.wrapping_sub(b),
                        Op::Mul => a.wrapping_mul(b),
                        Op::Lt => (a < b) as i32,
                        _ => (a == b) as i32,
                    });
                }
                Op::Not => {
                    let a = pop!();
                    stack.push((a == 0) as i32);
                }
                Op::Jz(t) | Op::Jmp(t) => {
                    let t = t as usize;
                    let take = if matches!(op, Op::Jz(_)) { pop!() == 0 } else { true };
                    if take {
                        if t > program.code.len() {
                            fail!(Fault::BadJump);
                        }
                        pc = t;
                    }
                }
                Op::Load(s) => {
                    let Some(&v) = snapshot.get(s as usize) else { fail!(Fault::BadSlot) };
                    if stack.len() >= max_stack {
                        fail!(Fault::StackOverflow);
                    }
                    stack.push(v);
                }
                Op::LoadAt(base, span) => {
                    // Pops one and pushes one, so the stack cannot grow here.
                    let index = pop!();
                    let slot = usize::try_from(index).ok().filter(|i| *i < usize::from(span)).map(|i| usize::from(base) + i);
                    let Some(&v) = slot.and_then(|slot| snapshot.get(slot)) else { fail!(Fault::BadSlot) };
                    stack.push(v);
                }
                Op::LoadClamp(base, span) => {
                    // Pops one and pushes one. The index is pulled into
                    // 0..span; only a slot outside the snapshot can fault.
                    let index = pop!();
                    let last = usize::from(span).saturating_sub(1);
                    let offset = usize::try_from(index.max(0)).map_or(last, |i| i.min(last));
                    let Some(&v) = snapshot.get(usize::from(base) + offset) else { fail!(Fault::BadSlot) };
                    stack.push(v);
                }
                Op::Store(s) => {
                    let v = pop!();
                    if usize::from(s) >= max_locals {
                        fail!(Fault::BadSlot);
                    }
                    let Some(slot) = self.locals.get_mut(s as usize) else { fail!(Fault::BadSlot) };
                    *slot = v;
                }
                Op::Req(action) => {
                    let c = pop!();
                    let b = pop!();
                    let a = pop!();
                    if out.requests.len() < max_requests {
                        out.requests.push(Request { action, args: [a, b, c] });
                    } else if limits.strict_requests {
                        fail!(Fault::RequestCap);
                    }
                }
                Op::Halt => break,
                Op::Yield => {
                    // A resume point past u16 cannot be stored; treat it as a bad jump.
                    let Ok(resume) = u16::try_from(pc) else { fail!(Fault::BadJump) };
                    self.pc = resume;
                    out.yielded = true;
                    break;
                }
            }
        }
        out
    }
}

/// One action a program may request; see assets/vm.ron.
#[derive(serde::Deserialize, Clone, Debug)]
pub struct ActionDef {
    pub id: u8,
    pub name: String,
    pub args: u8,
    #[serde(default)]
    pub max_x: i32,
    #[serde(default)]
    pub max_y: i32,
    /// true pulls an argument outside its range to the nearest end (x and y
    /// to 0..=max, value to 0..=255) instead of faulting the block with
    /// `BadRequest`; absent means false.
    #[serde(default)]
    pub clamp: bool,
}

#[derive(serde::Deserialize, Clone, Debug, Default)]
pub struct Table {
    pub abi: u16,
    pub max_code: u16,
    pub max_requests: u8,
    #[serde(default)]
    pub actions: Vec<ActionDef>,
    #[serde(default)]
    pub display_program: Vec<Op>,
    /// Instructions one run may spend; 0 or absent means the engine cap.
    #[serde(default)]
    pub max_steps: u32,
    /// Add, Sub and Mul fault on overflow instead of wrapping; absent means wrap.
    #[serde(default)]
    pub checked_math: bool,
    /// Values one run may hold on its stack; 0 or absent means the engine cap.
    #[serde(default)]
    pub max_stack: u16,
    /// Local slots a program may write; 0 or absent means the engine cap.
    #[serde(default)]
    pub max_locals: u8,
    /// A request past max_requests faults the block; absent means it is dropped.
    #[serde(default)]
    pub strict_requests: bool,
    /// Instructions all blocks together may spend in one factory tick; 0 or
    /// absent means no shared budget. See `tick_displays`.
    #[serde(default)]
    pub tick_budget: u32,
    /// Under a shared budget, blocks that have run least go first, so none
    /// waits forever; absent means plain position order.
    #[serde(default)]
    pub budget_fair: bool,
    /// Load-time check also refuses snapshot reads out of range and requests
    /// for unlisted actions; absent means those fault only when reached.
    #[serde(default)]
    pub strict_load: bool,
    /// Program text in the script form (`set`, `if`, `act`, `yield`), compiled
    /// to ops at load and run instead of `display_program`; empty or absent
    /// keeps the op list. See `compile`.
    #[serde(default)]
    pub display_source: String,
    /// Snapshot slot each script query reads when `display_source` is
    /// compiled; empty or absent refuses every query. See `compile_with`.
    #[serde(default)]
    pub queries: Vec<QueryDef>,
    /// A block halted by a run-time fault starts its program again, with
    /// cleared locals and its cells kept, once its tick count reaches a
    /// multiple of this; 0 or absent means it stays halted.
    #[serde(default)]
    pub fault_restart: u32,
    /// A run that spends max_steps with an empty stack pauses and resumes at
    /// the same instruction next tick instead of faulting; absent means fault.
    #[serde(default)]
    pub budget_yield: bool,
    /// A run that ends in a fault (in the interpreter or on a refused
    /// request) puts the locals back as they were when the run began, so a
    /// faulted run changes nothing; absent keeps the locals it wrote.
    #[serde(default)]
    pub fault_rollback: bool,
}

/// One script query a compiled program may read; see assets/vm.ron.
#[derive(serde::Deserialize, Clone, Copy, Debug)]
pub struct QueryDef {
    /// Query id from assets/script_limits.ron.
    pub id: u8,
    /// Snapshot slot the query reads; its arguments are not evaluated.
    pub slot: u8,
    /// Slots the query's first argument may pick from, starting at `slot`.
    /// 0 or 1 (the default) ignores the arguments. Above 1 the first argument
    /// must be a whole number written in the program, 0 to span - 1.
    #[serde(default)]
    pub span: u8,
    /// Only matters with span above 1. true pulls an argument outside the
    /// span to its nearest end instead of refusing or faulting; absent
    /// means false.
    #[serde(default)]
    pub clamp: bool,
}

/// Compiles a parsed script program to bytecode. Variable n is local n: `set`
/// stores it, and a read loads snapshot slot `SNAPSHOT_FIXED + n`, the value
/// the local had when this tick began. `act` passes its id straight to `Req`,
/// so ids must match the vm.ron action list. Math follows the vm.ron
/// `checked_math` rule, not the script form's saturating math. Queries are
/// refused with `BadSlot` here; `compile_with` maps them through a table.
pub fn compile(source: &super::script::Program, abi: u16, max_code: u16) -> Result<Program, Fault> {
    compile_with(source, abi, max_code, &[])
}

/// `compile` with a query table: a query whose id has a row becomes one read
/// of that row's snapshot slot (arguments are dropped unevaluated; they have
/// no effects). A query without a row, or a slot outside the snapshot, is
/// refused with `BadSlot`.
pub fn compile_with(source: &super::script::Program, abi: u16, max_code: u16, queries: &[QueryDef]) -> Result<Program, Fault> {
    let mut code = Vec::new();
    emit_block(&source.code, &mut code, Emit { max: usize::from(max_code), queries }, 0)?;
    Ok(Program { abi, code })
}

/// What the emitters need besides the output: the code cap and the query rows.
#[derive(Clone, Copy)]
struct Emit<'a> {
    max: usize,
    queries: &'a [QueryDef],
}

fn emit_expr(e: &super::script::Expr, out: &mut Vec<Op>, cx: Emit, depth: u8) -> Result<(), Fault> {
    let max = cx.max;
    use super::script::{Expr, Op as S};
    if depth > super::script::MAX_DEPTH || out.len() >= max {
        return Err(Fault::CodeSize);
    }
    let d = depth + 1;
    match e {
        Expr::Int(v) => out.push(Op::Push(*v)),
        Expr::Var(slot) => {
            let slot = usize::from(*slot);
            if slot >= MAX_LOCALS {
                return Err(Fault::BadSlot);
            }
            out.push(Op::Load(u8::try_from(SNAPSHOT_FIXED + slot).map_err(|_| Fault::BadSlot)?));
        }
        Expr::Query(id, first, _) => {
            let row = cx.queries.iter().find(|row| row.id == *id).ok_or(Fault::BadSlot)?;
            // With a span above 1 the first argument picks the slot at compile
            // time when it is a literal inside the span. Any other argument is
            // evaluated when the program runs and read through `LoadAt`,
            // which faults the block if the value falls outside the span.
            let offset = match (row.span, first.as_ref()) {
                (0 | 1, _) => 0,
                // Clamp row: a literal outside the span reads the nearest end.
                (span, Expr::Int(n)) if row.clamp => u8::try_from((*n).clamp(0, i32::from(span) - 1)).map_err(|_| Fault::BadSlot)?,
                (span, Expr::Int(n)) =>u8::try_from(*n).ok().filter(|n| *n < span).ok_or(Fault::BadSlot)?,
                (span, index) => {
                    if usize::from(row.slot) + usize::from(span) > SNAPSHOT_LEN {
                        return Err(Fault::BadSlot);
                    }
                    emit_expr(index, out, cx, d)?;
                    if out.len() >= max {
                        return Err(Fault::CodeSize);
                    }
                    out.push(if row.clamp { Op::LoadClamp(row.slot, span) } else { Op::LoadAt(row.slot, span) });
                    return Ok(());
                }
            };
            let slot = row.slot.checked_add(offset).ok_or(Fault::BadSlot)?;
            if usize::from(slot) >= SNAPSHOT_LEN {
                return Err(Fault::BadSlot);
            }
            out.push(Op::Load(slot));
        }
        Expr::Not(x) => {
            emit_expr(x, out, cx, d)?;
            out.push(Op::Not);
        }
        Expr::Bin(op, a, b) => {
            // And / Or work on truth values: each side is reduced to 0 or 1 first.
            let truth = matches!(op, S::And | S::Or);
            for side in [a, b] {
                emit_expr(side, out, cx, d)?;
                match op {
                    S::And => out.extend([Op::Not, Op::Not]),
                    S::Or => out.push(Op::Not),
                    _ => {}
                }
            }
            out.push(match op {
                S::Add => Op::Add,
                S::Sub => Op::Sub,
                S::Lt => Op::Lt,
                S::Eq => Op::Eq,
                S::Mul | S::And | S::Or => Op::Mul,
            });
            // Or is "not (both false)".
            if truth && matches!(op, S::Or) {
                out.push(Op::Not);
            }
        }
    }
    Ok(())
}

fn emit_block(stmts: &[super::script::Stmt], out: &mut Vec<Op>, cx: Emit, depth: u8) -> Result<(), Fault> {
    use super::script::Stmt;
    let max = cx.max;
    if depth > super::script::MAX_DEPTH {
        return Err(Fault::CodeSize);
    }
    // Rewrites the placeholder jump at `at` to land on the next op emitted.
    fn patch(out: &mut [Op], at: usize) -> Result<(), Fault> {
        let target = u16::try_from(out.len()).map_err(|_| Fault::CodeSize)?;
        match out.get_mut(at) {
            Some(Op::Jz(t) | Op::Jmp(t)) => {
                *t = target;
                Ok(())
            }
            _ => Err(Fault::BadJump),
        }
    }
    for s in stmts {
        match s {
            Stmt::Set(slot, e) => {
                if usize::from(*slot) >= MAX_LOCALS {
                    return Err(Fault::BadSlot);
                }
                emit_expr(e, out, cx, 0)?;
                out.push(Op::Store(*slot));
            }
            Stmt::If(cond, yes, no) => {
                emit_expr(cond, out, cx, 0)?;
                let skip_yes = out.len();
                out.push(Op::Jz(0));
                emit_block(yes, out, cx, depth + 1)?;
                if no.is_empty() {
                    patch(out, skip_yes)?;
                } else {
                    let skip_no = out.len();
                    out.push(Op::Jmp(0));
                    patch(out, skip_yes)?;
                    emit_block(no, out, cx, depth + 1)?;
                    patch(out, skip_no)?;
                }
            }
            Stmt::Act(id, args) => {
                for arg in args {
                    emit_expr(arg, out, cx, 0)?;
                }
                out.push(Op::Req(*id));
            }
            Stmt::Yield => out.push(Op::Yield),
        }
        if out.len() > max {
            return Err(Fault::CodeSize);
        }
    }
    Ok(())
}

impl Table {
    /// The table's caps for one run, each no looser than the engine cap.
    pub fn limits(&self) -> Limits {
        let or_engine = |value: usize, engine: usize| if value == 0 { engine } else { value.min(engine) };
        Limits {
            steps: self.step_cap(),
            stack: or_engine(usize::from(self.max_stack), MAX_STACK),
            locals: or_engine(usize::from(self.max_locals), MAX_LOCALS),
            requests: usize::from(self.max_requests).min(MAX_REQUESTS),
            checked: self.checked_math,
            strict_requests: self.strict_requests,
            budget_yield: self.budget_yield,
        }
    }

    pub fn step_cap(&self) -> u32 {
        if self.max_steps == 0 { MAX_STEPS } else { self.max_steps.min(MAX_STEPS) }
    }
}

const VM_RON: &str = include_str!("../../../../../assets/vm.ron");
/// Table, its display program, and the program's load-time fault if it was refused.
static TABLE: std::sync::LazyLock<(Table, Program, Option<Fault>)> = std::sync::LazyLock::new(|| {
    let table: Table = ron::from_str(VM_RON).unwrap_or_else(|error| {
        eprintln!("[assets] vm.ron refused: {error}");
        Table::default()
    });
    // Text source, when given, replaces the op list; a source that does not
    // parse or compile leaves an empty program and refuses the block.
    let (program, compile_fault) = if table.display_source.trim().is_empty() {
        (Program { abi: table.abi, code: table.display_program.clone() }, None)
    } else {
        // Either front end: text, or a node list when the source starts with
        // `nodes `. Both give the same program form, so one compiler serves both.
        let compiled = super::script::parse_front(table.display_source.trim())
            .map_err(|error| {
                eprintln!("[assets] vm.ron display_source did not parse: {error:?}");
                Fault::BadRequest
            })
            .and_then(|source| compile_with(&source, table.abi, table.max_code, &table.queries));
        match compiled {
            Ok(program) => (program, None),
            Err(fault) => (Program { abi: table.abi, code: Vec::new() }, Some(fault)),
        }
    };
    let refused = compile_fault.or_else(|| program.check(&table).err());
    if let Some(fault) = refused {
        eprintln!("[assets] vm.ron display_program refused: {fault:?}");
    }
    (table, program, refused)
});

pub fn table() -> &'static Table {
    &TABLE.0
}

pub const CELLS_SIDE: usize = 16;
pub const SET_CELL: u8 = 0;
/// Action 1: the block's output level, 0..=15. Only its first argument is used.
pub const SET_LEVEL: u8 = 1;
/// Snapshot slots before the block's own locals: tick count, signal level, stored power.
pub const SNAPSHOT_FIXED: usize = 3;
/// Snapshot slots after the locals, read from the block itself each tick:
/// its mode setting, then the items it holds. Both are levels 0..=15.
pub const SLOT_MODE: usize = SNAPSHOT_FIXED + MAX_LOCALS;
pub const SLOT_ITEMS: usize = SLOT_MODE + 1;
/// Sensor slot: machines touching the block's six faces, 0..=6.
pub const SLOT_NEIGHBOURS: usize = SLOT_ITEMS + 1;
/// Inventory sensor slot: items held by the machines touching the block, 0..=15.
pub const SLOT_STOCK: usize = SLOT_NEIGHBOURS + 1;
/// Power sensor slot: machines touching the block that hold stored power, 0..=6.
pub const SLOT_CHARGED: usize = SLOT_STOCK + 1;
/// Link slot: the highest output level among display blocks touching the
/// block, 0..=15, as those levels stood before any block ran this tick.
pub const SLOT_LINK: usize = SLOT_CHARGED + 1;
pub const SNAPSHOT_LEN: usize = SLOT_LINK + 1;
const FACES: [glam::IVec3; 6] =
    [glam::IVec3::X, glam::IVec3::NEG_X, glam::IVec3::Y, glam::IVec3::NEG_Y, glam::IVec3::Z, glam::IVec3::NEG_Z];
const LEVEL_MAX: u32 = 15;

/// A display block: 16x16 one-byte cells written by its program's requests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Display {
    pub vm: Vm,
    pub cells: [u8; CELLS_SIDE * CELLS_SIDE],
    pub ticks: u32,
    /// Set once; a faulted block stays halted with its cells as they were.
    pub fault: Option<Fault>,
    /// Snapshot slot 1 as last read by the program (not saved; reports only).
    pub signal: i32,
    /// Snapshot slots `SLOT_MODE` and `SLOT_ITEMS` as last read (not saved; reports only).
    pub inputs: [i32; 2],
    /// Snapshot slot `SLOT_NEIGHBOURS`, set by the caller before each run (not saved).
    pub neighbours: i32,
    /// Snapshot slot `SLOT_STOCK`, set by the caller before each run (not saved).
    pub stock: i32,
    /// Snapshot slot `SLOT_CHARGED`, set by the caller before each run (not saved).
    pub charged: i32,
    /// Instructions the last run spent, never above the table's cap (not saved; reports only).
    pub steps: u32,
    /// Output level last set by a `SET_LEVEL` request, 0..=15 (not saved; a
    /// loaded block reads 0 until its program sets it again).
    pub output: i32,
    /// Snapshot slot `SLOT_LINK`, set by the caller before each run (not saved).
    pub link: i32,
}

impl Default for Display {
    fn default() -> Self {
        Self { vm: Vm::default(), cells: [0; CELLS_SIDE * CELLS_SIDE], ticks: 0, fault: None, signal: 0, inputs: [0; 2], neighbours: 0, stock: 0, charged: 0, steps: 0, output: 0, link: 0 }
    }
}

impl Display {
    /// One program run. Requests are all checked against the table before any is applied.
    /// `inputs` fills the block's own slots: mode level, then held-items level.
    pub fn tick(&mut self, table: &Table, program: &Program, signal: i32, power: i32, inputs: [i32; 2]) {
        self.tick_counted(table, program, signal, power, inputs);
    }

    /// `tick`, returning the instructions the run spent (0 when it did not run).
    pub fn tick_counted(&mut self, table: &Table, program: &Program, signal: i32, power: i32, inputs: [i32; 2]) -> u32 {
        if self.fault.is_some() {
            // Bounded recovery (table `fault_restart` above 0): the halted
            // block keeps counting ticks, a saved value, so the restart tick
            // is the same after a save and load. The restart itself spends no
            // instructions; the program runs from its start on the next tick.
            if table.fault_restart > 0 {
                self.ticks = self.ticks.wrapping_add(1);
                if self.ticks % table.fault_restart == 0 {
                    self.fault = None;
                    self.vm = Vm::default();
                    self.steps = 0;
                }
            }
            return 0;
        }
        if program.code.len() > usize::from(table.max_code) {
            self.fault = Some(Fault::CodeSize);
            return 0;
        }
        // A saved resume point past this program (the table's program got
        // shorter since the save) restarts the program, as `decode` promises,
        // instead of faulting the block for good with `BadJump`.
        if usize::from(self.vm.pc) > program.code.len() {
            self.vm.pc = 0;
        }
        let mut snapshot = [0i32; SNAPSHOT_LEN];
        snapshot[0] = self.ticks as i32;
        snapshot[1] = signal;
        self.signal = signal;
        snapshot[2] = power;
        snapshot[SNAPSHOT_FIXED..SLOT_MODE].copy_from_slice(&self.vm.locals);
        snapshot[SLOT_MODE] = inputs[0];
        snapshot[SLOT_ITEMS] = inputs[1];
        snapshot[SLOT_NEIGHBOURS] = self.neighbours;
        snapshot[SLOT_STOCK] = self.stock;
        snapshot[SLOT_CHARGED] = self.charged;
        snapshot[SLOT_LINK] = self.link;
        self.inputs = inputs;
        // Locals as the run found them, for `fault_rollback`.
        let before = self.vm.locals;
        let out = self.vm.run_limits(program, &snapshot, table.limits());
        self.ticks = self.ticks.wrapping_add(1);
        self.steps = out.steps;
        if let Some(fault) = out.fault {
            self.fault = Some(fault);
            if table.fault_rollback {
                self.vm.locals = before;
            }
            return out.steps;
        }
        let mut writes = [(0usize, 0u8); MAX_REQUESTS];
        let count = out.requests.len().min(usize::from(table.max_requests)).min(MAX_REQUESTS);
        let mut cells = 0;
        let mut level = None;
        for request in &out.requests[..count] {
            // Output level requests are checked like cell writes: one bad
            // request faults the block before anything is applied.
            if request.action == SET_LEVEL {
                let Some(value) = level_write(table, request) else {
                    self.fault = Some(Fault::BadRequest);
                    if table.fault_rollback {
                        self.vm.locals = before;
                    }
                    return out.steps;
                };
                level = Some(value);
                continue;
            }
            let Some(cell) = cell_write(table, request) else {
                self.fault = Some(Fault::BadRequest);
                if table.fault_rollback {
                    self.vm.locals = before;
                }
                return out.steps;
            };
            writes[cells] = cell;
            cells += 1;
        }
        for &(index, value) in &writes[..cells] {
            self.cells[index] = value;
        }
        if let Some(value) = level {
            self.output = value;
        }
        out.steps
    }

    pub fn lit(&self) -> u32 {
        self.cells.iter().filter(|v| **v != 0).count() as u32
    }

    /// Saved words after the block position: ticks, fault code, resume point,
    /// the locals, then the cells packed four to a word. `DISPLAY_WORDS` in all.
    pub fn encode(&self, put: &mut impl FnMut(u32)) {
        put(self.ticks);
        put(self.fault.map_or(0, |f| FAULT_CODES.iter().position(|c| *c == f).map_or(0, |i| i as u32 + 1)));
        put(u32::from(self.vm.pc));
        for local in self.vm.locals {
            put(local as u32);
        }
        for word in self.cells.chunks_exact(4) {
            put(u32::from_le_bytes([word[0], word[1], word[2], word[3]]));
        }
    }

    /// Reads what `encode` wrote. An unknown fault code is refused; a resume
    /// point past the table's longest program restarts the program instead.
    pub fn decode(read: &mut impl FnMut() -> anyhow::Result<u32>, table: &Table) -> anyhow::Result<Self> {
        let mut display = Self { ticks: read()?, ..Self::default() };
        display.fault = match read()? {
            0 => None,
            code => Some(*FAULT_CODES.get(code as usize - 1).ok_or_else(|| anyhow::anyhow!("Invalid display fault"))?),
        };
        display.vm.pc = u16::try_from(read()?).ok().filter(|pc| *pc <= table.max_code).unwrap_or(0);
        for local in &mut display.vm.locals {
            *local = read()? as i32;
        }
        for word in display.cells.chunks_exact_mut(4) {
            word.copy_from_slice(&read()?.to_le_bytes());
        }
        Ok(display)
    }
}

/// Saved fault codes are index + 1 here (0 is no fault). Append only; never reorder.
const FAULT_CODES: [Fault; 10] = [
    Fault::Abi, Fault::Budget, Fault::StackOverflow, Fault::StackUnderflow, Fault::BadJump,
    Fault::BadSlot, Fault::CodeSize, Fault::BadRequest, Fault::Overflow, Fault::RequestCap,
];

/// Format 29 tail: display count, then position and state per service meter that has one.
pub fn encode_displays(factory: &super::Factory, put: &mut impl FnMut(u32)) {
    let saved = |p: &[i32; 3]| factory.nodes.get(&glam::IVec3::from_array(*p)).is_some_and(|n| n.kind == super::Kind::ServiceMeter);
    put(factory.displays.keys().filter(|p| saved(p)).count() as u32);
    for (p, display) in factory.displays.iter().filter(|(p, _)| saved(p)) {
        for v in p {
            put(*v as u32);
        }
        display.encode(put);
    }
}

/// Reads the format 29 tail into `factory.displays`; every record must sit on a service meter.
pub fn decode_displays(factory: &mut super::Factory, read: &mut impl FnMut() -> anyhow::Result<u32>) -> anyhow::Result<()> {
    let count = read()? as usize;
    anyhow::ensure!(count <= factory.nodes.len(), "Too many display records");
    for _ in 0..count {
        let p = [read()? as i32, read()? as i32, read()? as i32];
        anyhow::ensure!(
            factory.nodes.get(&glam::IVec3::from_array(p)).is_some_and(|n| n.kind == super::Kind::ServiceMeter),
            "Display record without its block"
        );
        let display = Display::decode(read, table())?;
        anyhow::ensure!(factory.displays.insert(p, display).is_none(), "Duplicate display record");
    }
    Ok(())
}

/// Cell index and value for a valid "set cell" request; None refuses it.
fn cell_write(table: &Table, request: &Request) -> Option<(usize, u8)> {
    let action = table.actions.iter().find(|a| a.id == request.action)?;
    if action.id != SET_CELL || action.args != 3 {
        return None;
    }
    let [x, y, value] = request.args;
    let side = CELLS_SIDE as i32 - 1;
    if action.clamp {
        // Bounded fallback: every argument lands on its nearest legal value,
        // so the request always writes one cell inside the display.
        let x = usize::try_from(x.clamp(0, action.max_x.clamp(0, side))).ok()?;
        let y = usize::try_from(y.clamp(0, action.max_y.clamp(0, side))).ok()?;
        return Some((y * CELLS_SIDE + x, u8::try_from(value.clamp(0, 255)).ok()?));
    }
    if x < 0 || y < 0 || x > action.max_x.min(side) || y > action.max_y.min(side) {
        return None;
    }
    Some((y as usize * CELLS_SIDE + x as usize, u8::try_from(value).ok()?))
}

/// Output level for a valid "set level" request; None refuses it. The table
/// must list action `SET_LEVEL` with one argument; `max_x` is its largest level.
fn level_write(table: &Table, request: &Request) -> Option<i32> {
    let action = table.actions.iter().find(|a| a.id == request.action)?;
    if action.id != SET_LEVEL || action.args != 1 {
        return None;
    }
    let top = action.max_x.clamp(0, LEVEL_MAX as i32);
    let level = request.args[0];
    if action.clamp {
        return Some(level.clamp(0, top));
    }
    (0..=top).contains(&level).then_some(level)
}

/// Runs every enabled display block once. Blocks are independent, so map order does not matter.
/// `signal` fills snapshot slot 1 for every block: the caller's signal level, 0 when it has none.
pub fn tick_displays(factory: &mut super::Factory, signal: i32) {
    let (table, program, refused) = &*TABLE;
    let nodes = &factory.nodes;
    factory.displays.retain(|p, _| nodes.get(&glam::IVec3::from_array(*p)).is_some_and(|n| n.kind == super::Kind::ServiceMeter));
    // Shared budget (table `tick_budget` above 0): blocks run in ascending
    // position order, each needing a full run's cap left in the budget; the
    // rest wait for a later tick with their state untouched. Off: map order,
    // which does not matter because blocks are independent.
    let mut meters: Vec<(&glam::IVec3, &super::Node)> = Vec::new();
    let budgeted = table.tick_budget > 0;
    if budgeted {
        meters.extend(nodes.iter().filter(|(_, n)| n.kind == super::Kind::ServiceMeter && n.enabled));
        // Fair order: fewest completed runs first (saved per block), position
        // breaking ties, so the budget rotates through every block.
        let displays = &factory.displays;
        let runs = |p: &glam::IVec3| if table.budget_fair { displays.get(&p.to_array()).map_or(0, |d| d.ticks) } else { 0 };
        meters.sort_by_cached_key(|(p, _)| (runs(p), p.to_array()));
    }
    // Output levels as they stood before any block runs, so a block reading a
    // touching block's level sees the same value whatever the run order.
    let levels: std::collections::BTreeMap<[i32; 3], i32> =
        factory.displays.iter().filter(|(_, d)| d.output > 0).map(|(p, d)| (*p, d.output)).collect();
    let mut left = table.tick_budget;
    let sorted = meters.into_iter();
    let unsorted = nodes.iter().filter(|_| !budgeted);
    for (p, node) in sorted.chain(unsorted) {
        if node.kind != super::Kind::ServiceMeter || !node.enabled {
            continue;
        }
        if budgeted && left < table.step_cap() {
            break;
        }
        let power = i32::try_from(node.energy).unwrap_or(i32::MAX);
        let neighbours = FACES.iter().filter(|face| nodes.contains_key(&(*p + **face))).count() as i32;
        // Inventory sensor: items in the touching machines, read before any block runs.
        let stock = FACES.iter().filter_map(|face| nodes.get(&(*p + *face)))
            .flat_map(|n| n.input.iter().chain(n.output.iter()))
            .fold(0u32, |sum, count| sum.saturating_add(*count));
        // Power sensor: touching machines with stored power, read before any block runs.
        let charged = FACES.iter().filter(|face| nodes.get(&(*p + **face)).is_some_and(|n| n.energy > 0)).count() as i32;
        // Link: the highest output level of the display blocks touching this one.
        let link = FACES.iter().filter_map(|face| levels.get(&(*p + *face).to_array())).copied().max().unwrap_or(0);
        let display = factory.displays.entry(p.to_array()).or_default();
        display.link = link.clamp(0, LEVEL_MAX as i32);
        display.charged = charged;
        display.neighbours = neighbours;
        display.stock = stock.min(LEVEL_MAX) as i32;
        // A program refused at load never runs; the block shows the load fault.
        if let Some(fault) = *refused {
            display.fault = Some(fault);
            continue;
        }
        let mode = node.mode.min(LEVEL_MAX) as i32;
        let held = node.input.iter().chain(node.output.iter()).fold(0u32, |sum, count| sum.saturating_add(*count));
        let spent = display.tick_counted(table, program, signal, power, [mode, held.min(LEVEL_MAX) as i32]);
        left = left.saturating_sub(spent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prog(code: Vec<Op>) -> Program {
        Program { abi: VM_ABI, code }
    }

    #[test]
    fn budget_stops_loops() {
        let o = Vm::default().run(&prog(vec![Op::Jmp(0)]), &[]);
        assert_eq!(o.fault, Some(Fault::Budget));
    }

    #[test]
    fn stack_overflow_and_bad_jump() {
        let o = Vm::default().run(&prog(vec![Op::Push(1), Op::Jmp(0)]), &[]);
        assert_eq!(o.fault, Some(Fault::StackOverflow));
        let o = Vm::default().run(&prog(vec![Op::Jmp(99)]), &[]);
        assert_eq!(o.fault, Some(Fault::BadJump));
    }

    #[test]
    fn deterministic_request_and_locals() {
        let p = prog(vec![Op::Load(0), Op::Dup, Op::Store(1), Op::Push(2), Op::Push(3), Op::Req(7), Op::Halt]);
        let (mut a, mut b) = (Vm::default(), Vm::default());
        let (x, y) = (a.run(&p, &[5]), b.run(&p, &[5]));
        assert_eq!(x, y);
        assert_eq!(x.requests, vec![Request { action: 7, args: [5, 2, 3] }]);
        assert_eq!(a.locals[1], 5);
    }
}
