//! Signal network (owner system M09): a pure fixed-step logic-graph evaluator
//! and the display cell grid a small data-defined program draws into.
//! Integer only, no randomness, no wall clock. Gates come from
//! `assets/signal_gates.ron`, programs from `assets/display_programs.ron`.
//! Runs only while the `signal_network` world system is on.
#![allow(dead_code)]

pub use engine_content::SignalGateOp as GateOp;
use engine_content::{DisplayProgramDef, DisplaySel, DisplayStep};

/// Unconnected input slot.
pub const NONE: u16 = 0xFFFF;
pub const MAX_NODES: usize = 256;
pub const MAX_LEVEL: u8 = 15;
pub const MAX_DELAY: u8 = 15;

/// `out` is this step's value; `reg` is the stored value of a `Latch`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignalNode {
    pub op: GateOp,
    pub ins: [u16; 2],
    pub arg: u8,
    pub out: u8,
    pub reg: u8,
}

impl SignalNode {
    pub fn new(op: GateOp, ins: [u16; 2], arg: u8) -> Self {
        Self { op, ins, arg, out: 0, reg: 0 }
    }
}

/// Nodes plus the evaluation order computed once by `build`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SignalGraph {
    pub nodes: Vec<SignalNode>,
    pub order: Vec<u16>,
    /// One ring of 4-bit levels per node; only `Delay` nodes use theirs.
    rings: Vec<u64>,
    step: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BuildError {
    TooManyNodes(usize),
    /// Node `node` names input `input`, which is not a node.
    BadInput { node: u16, input: u16 },
    /// A loop of same-step gates with no register in it; holds one node on it.
    Cycle(u16),
    UnknownGate(String),
}

fn is_register(op: GateOp) -> bool {
    matches!(op, GateOp::Latch | GateOp::Delay)
}

/// Checks the inputs and sorts the nodes so every same-step input comes first.
/// Ties go to the lower index. Registers read the previous step, so their
/// inputs do not count as same-step edges.
pub fn build(nodes: Vec<SignalNode>) -> Result<SignalGraph, BuildError> {
    let n = nodes.len();
    if n > MAX_NODES { return Err(BuildError::TooManyNodes(n)); }
    let mut waiting = vec![0u8; n];
    for (i, node) in nodes.iter().enumerate() {
        for &input in &node.ins {
            if input == NONE { continue; }
            if usize::from(input) >= n { return Err(BuildError::BadInput { node: i as u16, input }); }
            if !is_register(node.op) { waiting[i] += 1; }
        }
    }
    let mut done = vec![false; n];
    let mut order = Vec::with_capacity(n);
    while order.len() < n {
        let Some(next) = (0..n).find(|&i| !done[i] && waiting[i] == 0) else {
            let stuck = (0..n).find(|&i| !done[i]).unwrap_or(0);
            return Err(BuildError::Cycle(stuck as u16));
        };
        done[next] = true;
        order.push(next as u16);
        for (i, node) in nodes.iter().enumerate() {
            if done[i] || is_register(node.op) { continue; }
            let uses = node.ins.iter().filter(|&&input| usize::from(input) == next).count() as u8;
            waiting[i] = waiting[i].saturating_sub(uses);
        }
    }
    Ok(SignalGraph { rings: vec![0; n], nodes, order, step: 0 })
}

/// Builds the graph a display program row describes, naming gates by table id.
pub fn build_program(def: &DisplayProgramDef) -> Result<SignalGraph, BuildError> {
    let gates = engine_content::signal_gates();
    let mut nodes = Vec::with_capacity(def.nodes.len().min(MAX_NODES));
    for row in &def.nodes {
        let gate = gates.iter().find(|g| g.id == row.gate).ok_or_else(|| BuildError::UnknownGate(row.gate.clone()))?;
        let mut ins = [NONE; 2];
        let n = usize::from(gate.inputs).min(ins.len());
        for (slot, &input) in ins.iter_mut().zip(row.ins.iter().take(n)) {
            *slot = input;
        }
        nodes.push(SignalNode::new(gate.op, ins, row.arg));
    }
    build(nodes)
}

/// One signal step: read inputs, walk `order`, write registers last.
/// Returns every node's output for this step, by node index.
pub fn eval_step(g: &mut SignalGraph, inputs: &[u8]) -> Vec<u8> {
    let step = g.step;
    for k in 0..g.order.len() {
        let i = usize::from(g.order[k]);
        let Some(&node) = g.nodes.get(i) else { continue };
        let read = |slot: usize| g.nodes.get(usize::from(node.ins[slot])).map_or(0, |n| n.out);
        let (a, b) = (read(0), read(1));
        let out = match node.op {
            GateOp::Const => node.arg.min(MAX_LEVEL),
            GateOp::Input => inputs.get(usize::from(node.arg)).copied().unwrap_or(0).min(MAX_LEVEL),
            GateOp::And => u8::from(a > 0 && b > 0) * MAX_LEVEL,
            GateOp::Or => u8::from(a > 0 || b > 0) * MAX_LEVEL,
            GateOp::Not => MAX_LEVEL - a.min(MAX_LEVEL),
            GateOp::Xor => u8::from((a > 0) != (b > 0)) * MAX_LEVEL,
            GateOp::Add => a.saturating_add(b).min(MAX_LEVEL),
            GateOp::Gt => u8::from(a > b) * MAX_LEVEL,
            // High for one step every `arg` steps (period 0 is treated as 1).
            GateOp::Clock => u8::from(step % u64::from(node.arg.max(1)) == 0) * MAX_LEVEL,
            GateOp::Latch => node.reg,
            GateOp::Delay => {
                let hold = u32::from(node.arg.clamp(1, MAX_DELAY));
                (g.rings.get(i).copied().unwrap_or(0) >> (4 * (hold - 1)) & 0xF) as u8
            }
        };
        g.nodes[i].out = out;
    }
    for i in 0..g.nodes.len() {
        let node = g.nodes[i];
        let read = |slot: usize| g.nodes.get(usize::from(node.ins[slot])).map_or(0, |n| n.out);
        match node.op {
            // Input 0 sets, input 1 resets; reset wins.
            GateOp::Latch => g.nodes[i].reg = if read(1) > 0 { 0 } else if read(0) > 0 { MAX_LEVEL } else { node.reg },
            GateOp::Delay => {
                let level = u64::from(read(0).min(MAX_LEVEL));
                if let Some(ring) = g.rings.get_mut(i) { *ring = (*ring << 4) | level; }
            }
            _ => {}
        }
    }
    g.step = g.step.wrapping_add(1);
    g.nodes.iter().map(|n| n.out).collect()
}

/// Like `eval_step`, but evaluates at an explicit step number (drives Clock gates).
pub fn eval_step_at(g: &mut SignalGraph, step: u64, inputs: &[u8]) -> Vec<u8> {
    g.step = step;
    eval_step(g, inputs)
}

/// Read-only probe: builds a graph from `(gate id, inputs, arg)` rows, runs `steps` (max 256)
/// steps with fixed `inputs`, returns the final outputs and the per-step output of the last node.
pub fn observe_rows(rows: &[(String, Vec<u16>, u8)], inputs: &[u8], steps: u32, start: u64) -> Result<(Vec<u8>, Vec<u8>), BuildError> {
    let gates = engine_content::signal_gates();
    if rows.len() > MAX_NODES { return Err(BuildError::TooManyNodes(rows.len())); }
    let mut nodes = Vec::with_capacity(rows.len());
    for (id, ins_in, arg) in rows.iter() {
        let gate = gates.iter().find(|g| &g.id == id).ok_or_else(|| BuildError::UnknownGate(id.clone()))?;
        let mut ins = [NONE; 2];
        for i in 0..usize::from(gate.inputs).min(ins.len()) {
            if let (Some(slot), Some(&input)) = (ins.get_mut(i), ins_in.get(i)) {
                *slot = input;
            }
        }
        nodes.push(SignalNode::new(gate.op, ins, *arg));
    }
    let mut g = build(nodes)?;
    let (mut last, mut trace) = (Vec::new(), Vec::new());
    for k in 0..u64::from(steps.clamp(1, 256)) {
        last = eval_step_at(&mut g, start.wrapping_add(k), inputs);
        trace.push(last.last().copied().unwrap_or(0));
    }
    Ok((last, trace))
}

/// Cell grid of one display, one 0..=15 level per cell, row-major.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayCells {
    pub w: u8,
    pub h: u8,
    pub cells: [u8; 256],
}

impl Default for DisplayCells {
    fn default() -> Self {
        Self { w: 16, h: 16, cells: [0; 256] }
    }
}

impl DisplayCells {
    pub fn lit(&self) -> usize {
        self.cells.iter().filter(|&&c| c > 0).count()
    }

    /// FNV-1a 64 of the size and cells, for determinism checks.
    pub fn hash(&self) -> u64 {
        [self.w, self.h].iter().chain(&self.cells).fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
    }
}

/// Steps the graph once, then runs the program's steps (at most 32) into `d`.
pub fn run_display(g: &mut SignalGraph, tick: u64, d: &mut DisplayCells, steps: &[DisplayStep]) {
    run_display_inputs(g, tick, d, steps, &[]);
}

/// `run_display` with world input channels for the graph's `Input` nodes.
pub fn run_display_inputs(g: &mut SignalGraph, tick: u64, d: &mut DisplayCells, steps: &[DisplayStep], inputs: &[u8]) {
    let outs = eval_step(g, inputs);
    let (w, h) = (usize::from(d.w.clamp(1, 16)), usize::from(d.h.clamp(1, 16)));
    let pick = |sel: DisplaySel, side: usize| -> usize {
        let raw = match sel {
            DisplaySel::TickModH => tick % h as u64,
            DisplaySel::TickModW => tick % w as u64,
            DisplaySel::Fixed(n) => u64::from(n),
            DisplaySel::Node(id) => u64::from(outs.get(usize::from(id)).copied().unwrap_or(0)),
        };
        (raw % side as u64) as usize
    };
    for step in steps.iter().take(engine_content::DISPLAY_PROGRAM_MAX_STEPS) {
        match *step {
            DisplayStep::Clear => d.cells = [0; 256],
            DisplayStep::FillRow(sel, level) => {
                let row = pick(sel, h);
                for x in 0..w { d.cells[row * 16 + x] = level.min(MAX_LEVEL); }
            }
            DisplayStep::FillCol(sel, level) => {
                let col = pick(sel, w);
                for y in 0..h { d.cells[y * 16 + col] = level.min(MAX_LEVEL); }
            }
        }
    }
}

/// A running display: graph, cells and step counter (not saved yet).
#[derive(Clone, Debug, Default)]
pub struct DisplayRun {
    pub graph: SignalGraph,
    pub cells: DisplayCells,
    pub tick: u64,
    /// Graph and cells of table rows 1.., in table order (at most `MAX_DISPLAYS - 1`).
    pub others: Vec<(SignalGraph, DisplayCells)>,
    /// World input channels read on the last step.
    pub inputs: [u8; INPUT_CHANNELS],
    /// Level read on `ACCESS_CHANNEL` on the last step.
    pub access: u8,
}

/// Channel after the link channels: the highest access-reader level in the world
/// (0 ready, 1 locked, 2 alarm). It sits past every older channel, so programs
/// written before it read the same values as before. The number is fixed (it
/// was `LINK_BASE` + the row cap of 19 when it landed) so raising the cap does
/// not move it; rows 19.. link one channel later, see `link_channel`.
pub const ACCESS_CHANNEL: usize = 22;
/// Channels handed to every graph: world, links and the access channel.
pub const CHANNEL_COUNT: usize = LINK_BASE + MAX_DISPLAYS + 1;

/// Link channel of program row `row`: `LINK_BASE + row`, stepping over
/// `ACCESS_CHANNEL` so no row's output lands on it.
pub fn link_channel(row: usize) -> usize {
    let channel = LINK_BASE + row;
    channel + usize::from(channel >= ACCESS_CHANNEL)
}

/// World input channels: 0 = machines placed, 1 = machines switched on,
/// 2 = machines holding stored energy, each 0..=15.
pub const INPUT_CHANNELS: usize = 3;
/// Program rows that run at once, whatever the table holds.
pub const MAX_DISPLAYS: usize = 20;
/// First link channel. Channel `LINK_BASE + n` carries the output level that
/// program row `n` had on the previous signal step (0 for a row with no
/// graph), so one program can read another. The one-step lag cuts any loop
/// between programs, the same way a register does inside a graph.
pub const LINK_BASE: usize = INPUT_CHANNELS;

/// Factory-tick entry point. Off drops the state, so a world with the system
/// off carries nothing. On runs the first program in the table once.
pub fn tick_display(slot: &mut Option<DisplayRun>, on: bool) {
    tick_display_inputs(slot, on, &[]);
}

/// `tick_display` with world input channels. The first table row stays the
/// display; the following rows (up to the cap) run beside it on the same step.
pub fn tick_display_inputs(slot: &mut Option<DisplayRun>, on: bool, inputs: &[u8]) {
    tick_display_access(slot, on, inputs, 0);
}

/// `tick_display_inputs` plus the access-reader level on `ACCESS_CHANNEL`.
pub fn tick_display_access(slot: &mut Option<DisplayRun>, on: bool, inputs: &[u8], access: u8) {
    if !on {
        *slot = None;
        return;
    }
    let programs = engine_content::display_programs();
    let Some(program) = programs.first() else { return };
    if slot.is_none() {
        // A program whose graph is rejected still draws, with no logic nodes.
        let others = programs.iter().skip(1).take(MAX_DISPLAYS - 1)
            .map(|p| (build_program(p).unwrap_or_default(), DisplayCells::default())).collect();
        *slot = Some(DisplayRun { graph: build_program(program).unwrap_or_default(), others, ..Default::default() });
    }
    if let Some(run) = slot {
        // World channels first, then every row's previous-step output, all
        // sampled before any graph steps so row order cannot change a result.
        let mut all = [0u8; CHANNEL_COUNT];
        run.access = access.min(MAX_LEVEL);
        for (slot, &level) in all.iter_mut().take(INPUT_CHANNELS).zip(inputs) { *slot = level.min(MAX_LEVEL); }
        let graphs = std::iter::once(&run.graph).chain(run.others.iter().map(|(graph, _)| graph));
        for (row, graph) in graphs.enumerate() {
            if let Some(slot) = all.get_mut(link_channel(row)) {
                *slot = graph.nodes.last().map_or(0, |n| n.out.min(MAX_LEVEL));
            }
        }
        if let Some(slot) = all.get_mut(ACCESS_CHANNEL) { *slot = run.access; }
        let inputs = &all[..];
        run_display_inputs(&mut run.graph, run.tick, &mut run.cells, &program.steps, inputs);
        for (p, (graph, cells)) in programs.iter().skip(1).zip(run.others.iter_mut()) {
            run_display_inputs(graph, run.tick, cells, &p.steps, inputs);
        }
        if let Some(head) = inputs.get(..INPUT_CHANNELS) { run.inputs.copy_from_slice(head); }
        run.tick = run.tick.wrapping_add(1);
    }
}

/// Per program row: (id, lit cells, first lit row), then the input channels.
pub fn display_rows(slot: &Option<DisplayRun>) -> Option<(Vec<(&'static str, usize, Option<usize>)>, [u8; INPUT_CHANNELS])> {
    let run = slot.as_ref()?;
    let programs = engine_content::display_programs();
    let grids = std::iter::once(&run.cells).chain(run.others.iter().map(|(_, cells)| cells));
    let rows = programs.iter().zip(grids)
        .map(|(p, d)| (p.id.as_str(), d.lit(), d.cells.iter().position(|&c| c > 0).map(|i| i / 16))).collect();
    Some((rows, run.inputs))
}

/// Output level of each running program that has a graph: (id, level of its
/// last node on the last step). Programs without nodes have no output.
pub fn display_outputs(slot: &Option<DisplayRun>) -> Option<Vec<(&'static str, u8)>> {
    let run = slot.as_ref()?;
    let programs = engine_content::display_programs();
    let graphs = std::iter::once(&run.graph).chain(run.others.iter().map(|(graph, _)| graph));
    Some(programs.iter().zip(graphs)
        .filter_map(|(p, g)| g.nodes.last().map(|n| (p.id.as_str(), n.out.min(MAX_LEVEL)))).collect())
}

/// Register state of each running program that has registers: (id, register
/// nodes, registers holding a non-zero value). This is the state a save has
/// to carry beside the cells.
pub fn display_registers(slot: &Option<DisplayRun>) -> Option<Vec<(&'static str, usize, usize)>> {
    let run = slot.as_ref()?;
    let programs = engine_content::display_programs();
    let graphs = std::iter::once(&run.graph).chain(run.others.iter().map(|(graph, _)| graph));
    Some(programs.iter().zip(graphs).filter_map(|(p, g)| {
        let held = |i: usize, n: &SignalNode| match n.op {
            GateOp::Latch => n.reg > 0,
            _ => g.rings.get(i).is_some_and(|&ring| ring != 0),
        };
        let registers = g.nodes.iter().enumerate().filter(|(_, n)| is_register(n.op));
        let (count, set) = registers.fold((0, 0), |(count, set), (i, n)| (count + 1, set + usize::from(held(i, n))));
        (count > 0).then_some((p.id.as_str(), count, set))
    }).collect())
}

/// (steps run, lit cells, first lit row, cell hash) of the running display.
pub fn display_status(slot: &Option<DisplayRun>) -> Option<(u64, usize, Option<usize>, u64)> {
    let run = slot.as_ref()?;
    let row = run.cells.cells.iter().position(|&c| c > 0).map(|i| i / 16);
    Some((run.tick, run.cells.lit(), row, run.cells.hash()))
}
