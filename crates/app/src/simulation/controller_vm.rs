//! Shared deterministic controller VM: one typed instruction set, integer-only
//! semantics, instruction/stack/action caps, deterministic yield and fault.
//! No wall-clock, no randomness: the same program and snapshot give the same
//! result. Front ends (glyph, text, node) compile to `Op`.
#![allow(dead_code)]

/// Bounded read-only snapshot of machine state, indexed by slot.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub slots: Vec<i64>,
}

/// Versioned, bounded action request emitted by a program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Action {
    pub version: u8,
    pub channel: u16,
    pub value: i64,
}

pub const ACTION_VERSION: u8 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
pub enum Op {
    Push(i64),
    Query(u16),
    Add,
    Sub,
    Mul,
    Lt,
    Eq,
    Not,
    Dup,
    Drop,
    /// Absolute jump target (instruction index).
    Jump(u16),
    /// Pop; jump if zero.
    JumpIfZero(u16),
    /// Pop value; emit action on channel.
    Emit(u16),
    /// End the tick; resume at next instruction on the next run.
    Yield,
    Halt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub struct Caps {
    pub max_instructions: u32,
    pub max_stack: u16,
    pub max_actions: u16,
    pub max_program: u16,
}

impl Default for Caps {
    fn default() -> Self {
        Self { max_instructions: 256, max_stack: 32, max_actions: 8, max_program: 512 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    ProgramTooLong,
    BadJump,
    StackOverflow,
    StackUnderflow,
    BadQuery,
    ActionLimit,
    Overflow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Halted,
    /// Yielded voluntarily.
    Yielded,
    /// Instruction budget reached; resumes next run.
    BudgetExhausted,
    Faulted(Fault),
}

#[derive(serde::Deserialize)]
struct ProgramFile {
    #[serde(default)]
    slots: Vec<i64>,
    #[serde(default)]
    ops: Vec<Op>,
    #[serde(default)]
    glyphs: Vec<Vec<u8>>,
    /// Optional lower instruction budget; never raised above the default cap.
    #[serde(default)]
    max_instructions: Option<u32>,
    /// Optional lower stack depth cap; never raised above the default.
    #[serde(default)]
    max_stack: Option<u16>,
    /// Optional lower action cap; never raised above the default.
    #[serde(default)]
    max_actions: Option<u16>,
    /// Optional lower program length cap; never raised above the default.
    #[serde(default)]
    max_program: Option<u16>,
}

/// Parse a RON program file, run it once on its snapshot and describe the
/// emitted actions and how the run ended. Returns JSON text.
pub(crate) fn run_file(text: &str) -> Result<String, String> {
    let file: ProgramFile = ron::from_str(text).map_err(|e| format!("program parse: {e}"))?;
    let mut caps = Caps::default();
    if let Some(n) = file.max_instructions {
        caps.max_instructions = n.min(caps.max_instructions);
    }
    if let Some(n) = file.max_stack {
        caps.max_stack = n.min(caps.max_stack);
    }
    if let Some(n) = file.max_actions {
        caps.max_actions = n.min(caps.max_actions);
    }
    if let Some(n) = file.max_program {
        caps.max_program = n.min(caps.max_program);
    }
    if file.slots.len() > 256 {
        return Err(format!("program parse: {} slots exceeds the 256 slot cap", file.slots.len()));
    }
    let program = if !file.glyphs.is_empty() {
        compile_glyphs(&file.glyphs, &caps).map_err(|e| format!("glyph compile: {e:?}"))?
    } else {
        compile(&file.ops, &caps).map_err(|f| format!("compile fault: {f:?}"))?
    };
    let snap = Snapshot { slots: file.slots };
    let mut vm = Vm::default();
    let outcome = vm.run(&program, &snap, &caps);
    let used = vm.executed;
    let lines: Vec<String> = vm
        .actions
        .iter()
        .map(|a| format!("v{} ch{} = {}", a.version, a.channel, a.value))
        .collect();
    let stack: Vec<String> = vm.stack.iter().map(|v| v.to_string()).collect();
    Ok(format!("{}\u{1f}{:?}\u{1f}{}\u{1f}{}\u{1f}{}", lines.len(), outcome, used, stack.join(","), lines.join("\n")))
}

/// Validate a program once (bytecode compile step for all front ends).
pub fn compile(ops: &[Op], caps: &Caps) -> Result<Vec<Op>, Fault> {
    if ops.len() > caps.max_program as usize {
        return Err(Fault::ProgramTooLong);
    }
    for op in ops {
        if let Op::Jump(t) | Op::JumpIfZero(t) = op {
            if *t as usize > ops.len() {
                return Err(Fault::BadJump);
            }
        }
    }
    Ok(ops.to_vec())
}

#[derive(Clone, Debug, Default)]
pub struct Vm {
    pub pc: usize,
    pub stack: Vec<i64>,
    pub actions: Vec<Action>,
    /// Instructions executed in the last `run`.
    pub executed: u32,
}

impl Vm {
    /// Run until halt, yield, fault or the instruction cap. Actions are
    /// appended in program order.
    pub fn run(&mut self, program: &[Op], snap: &Snapshot, caps: &Caps) -> Outcome {
        self.actions.clear();
        self.executed = 0;
        let mut budget = caps.max_instructions;
        loop {
            let Some(op) = program.get(self.pc).copied() else {
                return Outcome::Halted;
            };
            if budget == 0 {
                return Outcome::BudgetExhausted;
            }
            budget -= 1;
            self.executed = self.executed.saturating_add(1);
            self.pc += 1;
            if let Err(f) = self.step(op, snap, caps) {
                return match f {
                    Step::Out(o) => o,
                    Step::Fault(f) => Outcome::Faulted(f),
                };
            }
        }
    }

    fn pop(&mut self) -> Result<i64, Step> {
        self.stack.pop().ok_or(Step::Fault(Fault::StackUnderflow))
    }

    fn push(&mut self, v: i64, caps: &Caps) -> Result<(), Step> {
        if self.stack.len() >= caps.max_stack as usize {
            return Err(Step::Fault(Fault::StackOverflow));
        }
        self.stack.push(v);
        Ok(())
    }

    fn step(&mut self, op: Op, snap: &Snapshot, caps: &Caps) -> Result<(), Step> {
        match op {
            Op::Push(v) => self.push(v, caps)?,
            Op::Query(i) => {
                let v = *snap.slots.get(i as usize).ok_or(Step::Fault(Fault::BadQuery))?;
                self.push(v, caps)?;
            }
            Op::Add | Op::Sub | Op::Mul | Op::Lt | Op::Eq => {
                let b = self.pop()?;
                let a = self.pop()?;
                let r = match op {
                    Op::Add => a.checked_add(b),
                    Op::Sub => a.checked_sub(b),
                    Op::Mul => a.checked_mul(b),
                    Op::Lt => Some((a < b) as i64),
                    _ => Some((a == b) as i64),
                }
                .ok_or(Step::Fault(Fault::Overflow))?;
                self.push(r, caps)?;
            }
            Op::Not => {
                let a = self.pop()?;
                self.push((a == 0) as i64, caps)?;
            }
            Op::Dup => {
                let a = *self.stack.last().ok_or(Step::Fault(Fault::StackUnderflow))?;
                self.push(a, caps)?;
            }
            Op::Drop => {
                self.pop()?;
            }
            Op::Jump(t) => self.pc = t as usize,
            Op::JumpIfZero(t) => {
                if self.pop()? == 0 {
                    self.pc = t as usize;
                }
            }
            Op::Emit(channel) => {
                let value = self.pop()?;
                if self.actions.len() >= caps.max_actions as usize {
                    return Err(Step::Fault(Fault::ActionLimit));
                }
                self.actions.push(Action { version: ACTION_VERSION, channel, value });
            }
            Op::Yield => return Err(Step::Out(Outcome::Yielded)),
            Op::Halt => return Err(Step::Out(Outcome::Halted)),
        }
        Ok(())
    }
}

/// Staff-drawn glyph front end: a pattern is a stroke sequence on a hex grid
/// (direction steps 0..6). Known stroke sequences map to ops; unknown ones fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlyphError {
    UnknownPattern(usize),
    MissingOperand(usize),
    Program(Fault),
}

/// Stroke code: each stroke is a direction 0..=5; a pattern is up to 6 strokes
/// packed base-6 with a leading 1 sentinel (so lengths are distinct).
pub fn stroke_code(strokes: &[u8]) -> u32 {
    strokes.iter().fold(1u32, |a, s| a.wrapping_mul(6).wrapping_add((*s % 6) as u32))
}

/// Opcode glyph table by stroke code; operand-carrying glyphs consume the
/// next pattern as a number (stroke count = value) in `compile_glyphs`.
fn glyph_op(code: u32) -> Option<Op> {
    Some(match code {
        c if c == stroke_code(&[0, 0]) => Op::Add,
        c if c == stroke_code(&[0, 1]) => Op::Sub,
        c if c == stroke_code(&[0, 2]) => Op::Mul,
        c if c == stroke_code(&[1, 0]) => Op::Lt,
        c if c == stroke_code(&[1, 1]) => Op::Eq,
        c if c == stroke_code(&[1, 2]) => Op::Not,
        c if c == stroke_code(&[2, 0]) => Op::Dup,
        c if c == stroke_code(&[2, 1]) => Op::Drop,
        c if c == stroke_code(&[3, 0]) => Op::Yield,
        c if c == stroke_code(&[3, 1]) => Op::Halt,
        _ => return None,
    })
}

const GLYPH_PUSH: &[u8] = &[4, 0];
const GLYPH_QUERY: &[u8] = &[4, 1];
const GLYPH_EMIT: &[u8] = &[4, 2];

/// Compile drawn patterns to the shared bytecode. Push/Query/Emit take the
/// following pattern's stroke count as their operand.
pub fn compile_glyphs(patterns: &[Vec<u8>], caps: &Caps) -> Result<Vec<Op>, GlyphError> {
    let mut ops = Vec::new();
    let mut i = 0;
    while i < patterns.len() {
        let code = stroke_code(&patterns[i]);
        let operand = |i: usize| {
            patterns.get(i + 1).map(|p| p.len() as i64).ok_or(GlyphError::MissingOperand(i))
        };
        if code == stroke_code(GLYPH_PUSH) {
            ops.push(Op::Push(operand(i)?));
            i += 1;
        } else if code == stroke_code(GLYPH_QUERY) {
            ops.push(Op::Query(operand(i)? as u16));
            i += 1;
        } else if code == stroke_code(GLYPH_EMIT) {
            ops.push(Op::Emit(operand(i)? as u16));
            i += 1;
        } else {
            ops.push(glyph_op(code).ok_or(GlyphError::UnknownPattern(i))?);
        }
        i += 1;
    }
    compile(&ops, caps).map_err(GlyphError::Program)
}

enum Step {
    Out(Outcome),
    Fault(Fault),
}
