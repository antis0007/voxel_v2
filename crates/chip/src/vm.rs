//! Small deterministic register bytecode machine with hard instruction and
//! memory caps. Reads a sensor snapshot, writes persistent slots, and emits at
//! most one bounded output request per wake.

/// Hard cap on executed instructions per wake.
pub const MAX_STEPS: u32 = 64;
/// Hard cap on program length.
pub const MAX_CODE: usize = 64;
/// Registers and persistent memory slots.
pub const SLOTS: usize = 8;
pub const VERSION: u8 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Const { dst: u8, val: i16 },
    Sense { dst: u8, ch: u8 },
    Load { dst: u8, slot: u8 },
    Store { slot: u8, src: u8 },
    Add { dst: u8, a: u8, b: u8 },
    Sub { dst: u8, a: u8, b: u8 },
    Lt { dst: u8, a: u8, b: u8 },
    And { dst: u8, a: u8, b: u8 },
    Not { dst: u8, a: u8 },
    Jmp { to: u8 },
    Jz { src: u8, to: u8 },
    Emit { src: u8 },
    Halt,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub version: u8,
    pub code: Vec<Op>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    BadVersion,
    TooLong,
    BadOperand,
    StepLimit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Halted,
    Fault(Fault),
}

/// Output request: a bounded on/off value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request(pub bool);

/// Run one wake. Falling off the end halts. Only the first `Emit` counts.
pub fn exec(prog: &Program, mem: &mut [i16; SLOTS], sense: &[i16]) -> (Outcome, Option<Request>) {
    if prog.version != VERSION {
        return (Outcome::Fault(Fault::BadVersion), None);
    }
    if prog.code.len() > MAX_CODE {
        return (Outcome::Fault(Fault::TooLong), None);
    }
    let mut regs = [0i16; SLOTS];
    let mut out = None;
    let (mut pc, mut steps) = (0usize, 0u32);
    let bad = |out| (Outcome::Fault(Fault::BadOperand), out);
    while let Some(&op) = prog.code.get(pc) {
        if steps >= MAX_STEPS {
            return (Outcome::Fault(Fault::StepLimit), out);
        }
        steps += 1;
        pc += 1;
        let r = |i: u8| regs.get(i as usize).copied();
        match op {
            Op::Const { dst, val } => match regs.get_mut(dst as usize) {
                Some(d) => *d = val,
                None => return bad(out),
            },
            Op::Sense { dst, ch } => match regs.get_mut(dst as usize) {
                Some(d) => *d = sense.get(ch as usize).copied().unwrap_or(0),
                None => return bad(out),
            },
            Op::Load { dst, slot } => match (mem.get(slot as usize).copied(), regs.get_mut(dst as usize)) {
                (Some(v), Some(d)) => *d = v,
                _ => return bad(out),
            },
            Op::Store { slot, src } => match (r(src), mem.get_mut(slot as usize)) {
                (Some(v), Some(m)) => *m = v,
                _ => return bad(out),
            },
            Op::Add { dst, a, b } | Op::Sub { dst, a, b } | Op::Lt { dst, a, b } | Op::And { dst, a, b } => {
                let (Some(x), Some(y)) = (r(a), r(b)) else { return bad(out) };
                let v = match op {
                    Op::Add { .. } => x.wrapping_add(y),
                    Op::Sub { .. } => x.wrapping_sub(y),
                    Op::Lt { .. } => (x < y) as i16,
                    _ => ((x != 0) && (y != 0)) as i16,
                };
                match regs.get_mut(dst as usize) {
                    Some(d) => *d = v,
                    None => return bad(out),
                }
            }
            Op::Not { dst, a } => {
                let Some(x) = r(a) else { return bad(out) };
                match regs.get_mut(dst as usize) {
                    Some(d) => *d = (x == 0) as i16,
                    None => return bad(out),
                }
            }
            Op::Jmp { to } => pc = to as usize,
            Op::Jz { src, to } => match r(src) {
                Some(0) => pc = to as usize,
                Some(_) => {}
                None => return bad(out),
            },
            Op::Emit { src } => match r(src) {
                Some(v) => {
                    if out.is_none() {
                        out = Some(Request(v != 0));
                    }
                }
                None => return bad(out),
            },
            Op::Halt => break,
        }
    }
    (Outcome::Halted, out)
}
