//! Railcraft-style brick multiblocks: the coke oven and the blast furnace.
//!
//! Each is a controller assembly (the oven door or the furnace tuyere) set in
//! the middle of one wall of a brick shell. Bricks are ordinary one-metre
//! assemblies, so a structure is checked against factory nodes and costs the
//! same at every voxel scale. Formation is recomputed only when the factory
//! topology changes. Pipes connect to the controller's exposed face.
//!
//! Neither structure uses electricity. They run on heat: the coke oven bakes
//! coal or timber. The blast furnace combines ironmaking and steelmaking
//! into two game modes. Temperature is kept in `Node::burn` (°C).
use super::{CAPACITY, COKE, Factory, Kind, Node, recipes};
use glam::IVec3;
use std::collections::HashSet;

pub const AMBIENT_C: u32 = 20;
pub const COKE_OVEN_WORKING_C: u32 = 900;
pub const COKE_OVEN_MAX_C: u32 = 1050;
pub const BLAST_MAX_C: u32 = 1650;
const HORIZONTAL: [IVec3; 4] = [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z];

/// Striking a controller with a hammer-class tool checks its shell now and
/// reports the brick count. Returns true when the strike was handled.
pub fn hammer_strike(world: &mut crate::world::World, p: IVec3, held: Option<crate::world::inventory::Item>) -> bool {
    if !held.is_some_and(|item| crate::world::mining::Tool::of(item).is_some_and(|t| t.heavy)) {
        return false;
    }
    let size = super::step(world);
    let anchor = super::anchor(p, size);
    if !world.factory.nodes.get(&anchor).is_some_and(|n| brick_kind(n.kind).is_some()) {
        return false;
    }
    world.factory.form_multiblocks(size);
    let Some(n) = world.factory.nodes.get(&anchor) else { return false };
    let text = if n.formed {
        format!("{} formed", n.kind.name())
    } else {
        // Re-check the best orientation and sort the faulty casings into gaps and wrong blocks.
        let (kind, into, found, needed) = (n.kind, -n.facing, n.structure.0, n.structure.1);
        let factory = &world.factory;
        let (mut missing, mut invalid) = (0u16, 0u16);
        factory.validate_footprint(anchor, into, size, |cell, expected| {
            if cell != anchor {
                match factory.nodes.get(&cell) {
                    None => missing += 1,
                    // A formed brick here belongs to another structure.
                    Some(b) if b.kind != expected || b.formed => invalid += 1,
                    Some(_) => {}
                }
            }
            Some(true)
        });
        let brick = brick_kind(kind).map_or("brick", |b| b.name());
        format!("{} incomplete: {} of {} bricks, {} missing, {} invalid (needs {}). {}", kind.name(), found, needed, missing, invalid, brick, super::guide::status(factory, anchor, size))
    };
    world.factory.focus = Some(anchor);
    world.expedition.say(text);
    true
}

/// Brick count a complete shell needs.
pub fn bricks_needed(kind: Kind) -> u16 {
    match kind {
        Kind::SmelteryController => 56,
        Kind::CokeOven => 26,
        Kind::BlastFurnace => 35,
        _ => 0,
    }
}
pub fn brick_kind(kind: Kind) -> Option<Kind> {
    match kind {
        Kind::SmelteryController => Some(Kind::SearedBrick),
        Kind::CokeOven => Some(Kind::CokeBrick),
        Kind::BlastFurnace => Some(Kind::BlastBrick),
        _ => None,
    }
}

/// Guide: shell cells still lacking a brick, given a world probe.
pub fn missing_cells(kind: Kind, p: IVec3, into: IVec3, size: i32, has_brick: impl Fn(IVec3) -> bool) -> Vec<IVec3> {
    shell(kind, p, into, size).into_iter().filter(|c| !has_brick(*c)).collect()
}

/// Cells of the shell when the controller at `p` faces outward along `-into`.
/// The coke oven is a 3 × 3 × 3 cube with the door in the middle of a wall;
/// the blast furnace is 3 wide, 4 tall and 3 deep with the tuyere on the
/// second course.
pub fn shell(kind: Kind, p: IVec3, into: IVec3, size: i32) -> Vec<IVec3> {
    if kind == Kind::SmelteryController {
        let centre=p+into*size*2;
        let mut cells=Vec::new();
        for y in -1..=1 {for z in -2i32..=2 {for x in -2i32..=2 {
            let q=centre+IVec3::new(x,y,z)*size;
            if q!=p && (y == -1 || x.abs()==2 || z.abs()==2) {cells.push(q);}
        }}}
        return cells;
    }
    let centre = p + into * size;
    let (low, high) = if kind == Kind::BlastFurnace { (-1, 2) } else { (-1, 1) };
    let mut cells = Vec::new();
    for y in low..=high {
        for z in -1..=1 {
            for x in -1..=1 {
                let c = centre + IVec3::new(x, y, z) * size;
                if c != p {
                    cells.push(c);
                }
            }
        }
    }
    cells
}

/// Controller working temperature target, in °C.
pub fn working_temperature(kind: Kind, mode: u32) -> u32 {
    match (kind, mode) {
        (Kind::CokeOven, 1) => 500,
        (Kind::CokeOven, 2) => 400,
        (Kind::CokeOven, 3) => 500,
        (Kind::CokeOven, 4) => 250,
        (Kind::CokeOven, _) => COKE_OVEN_WORKING_C,
        (Kind::BlastFurnace, 1) => 1400,
        _ => 1500,
    }
}

pub fn temperature(n: &Node) -> u32 {
    n.burn.max(AMBIENT_C)
}

pub(crate) struct Footprint {
    /// The controller anchor followed by the required shell anchors.
    pub(crate) cells: Vec<IVec3>,
    pub(crate) matching_bricks: u16,
    pub(crate) has_unloaded: bool,
    pub(crate) has_mismatch: bool,
}

impl Factory {
    /// Validate one orientation against the machine table and caller's cell view.
    /// The probe receives the anchor and required assembly kind. It returns
    /// None for unavailable data and Some(false) for a loaded assembly that
    /// fails the caller's checks.
    pub(crate) fn validate_footprint(
        &self,
        p: IVec3,
        into: IVec3,
        size: i32,
        mut probe: impl FnMut(IVec3, Kind) -> Option<bool>,
    ) -> Option<Footprint> {
        if size <= 0 || !HORIZONTAL.contains(&into) {
            return None;
        }
        let kind = self.nodes.get(&p)?.kind;
        let brick = brick_kind(kind)?;
        let mut footprint = Footprint {
            cells: Vec::with_capacity(usize::from(bricks_needed(kind)) + 1),
            matching_bricks: 0,
            has_unloaded: false,
            has_mismatch: false,
        };
        footprint.cells.push(p);
        footprint.cells.extend(shell(kind, p, into, size));
        for &cell in &footprint.cells {
            let actual = self.nodes.get(&cell).map(|n| n.kind);
            let expected = if cell == p {
                kind
            } else if kind == Kind::SmelteryController && actual == Some(Kind::SmelteryDrain) {
                Kind::SmelteryDrain
            } else {
                brick
            };
            match probe(cell, expected) {
                None => footprint.has_unloaded = true,
                Some(false) => footprint.has_mismatch = true,
                Some(true) if actual != Some(expected) => footprint.has_mismatch = true,
                Some(true) if cell != p => footprint.matching_bricks += 1,
                Some(true) => {},
            }
        }
        Some(footprint)
    }

    /// Recompute every controller's shell. Bricks belong to at most one
    /// structure; controllers are visited in a fixed order so the claim is
    /// deterministic.
    pub(super) fn form_multiblocks(&mut self, size: i32) {
        let mut controllers: Vec<IVec3> = self
            .nodes
            .iter()
            .filter(|(_, n)| brick_kind(n.kind).is_some())
            .map(|(p, _)| *p)
            .collect();
        controllers.sort_by_key(|p| (p.x, p.y, p.z));
        let mut claimed: HashSet<IVec3> = HashSet::new();
        for p in controllers {
            let kind = self.nodes[&p].kind;
            let mut best = (0u16, IVec3::NEG_Z);
            let mut best_footprint = None;
            for into in HORIZONTAL {
                let Some(footprint) = self.validate_footprint(p, into, size, |cell, _| {
                    Some(!claimed.contains(&cell))
                }) else {
                    continue;
                };
                if footprint.matching_bricks > best.0 {
                    best = (footprint.matching_bricks, into);
                    best_footprint = Some(footprint);
                }
            }
            let needed = bricks_needed(kind);
            let formed = best.0 == needed && best_footprint.as_ref().is_some_and(|footprint| {
                !footprint.has_unloaded && !footprint.has_mismatch
            });
            if formed && let Some(footprint) = best_footprint {
                claimed.extend(footprint.cells.into_iter().skip(1));
            }
            let Some(n) = self.nodes.get_mut(&p) else {
                continue;
            };
            n.formed = formed;
            n.structure = (best.0, needed);
            n.facing = -best.1;
        }
        // Bricks show whether they are part of a formed shell.
        let mut keys: Vec<IVec3> = self.nodes.keys().copied().collect();
        keys.sort_by_key(|p| (p.x, p.y, p.z));
        for p in keys {
            let Some(n) = self.nodes.get_mut(&p) else {
                continue;
            };
            if matches!(n.kind, Kind::CokeBrick | Kind::BlastBrick | Kind::SearedBrick | Kind::SmelteryDrain) {
                n.formed = claimed.contains(&p);
            }
        }
    }

    /// One 0.25 s tick of every coke oven and blast furnace.
    pub(super) fn run_multiblocks(&mut self, size: i32) {
        let grading = self.steel_grading;
        let mut keys: Vec<IVec3> = self.nodes.keys().copied().collect();
        keys.sort_by_key(|p| (p.x, p.y, p.z));
        for p in keys {
            let Some(n) = self.nodes.get_mut(&p) else { continue };
            match n.kind {
                // `steel_grading` mirrors the automation system switch each tick.
                Kind::CokeOven => coke_oven(n, size, grading),
                Kind::BlastFurnace => blast_furnace(n, grading),
                _ => {}
            }
        }
        self.share_furnace_heat(size);
        if self.mana_bursts {
            // Source: each formed coke oven leaks one vis per tick into its chunk.
            let mut src: Vec<IVec3> = self.nodes.iter().filter(|(_, n)| n.kind == Kind::CokeOven && n.formed).map(|(p, _)| *p).collect();
            src.sort_by_key(|p| (p.x, p.y, p.z));
            for p in src {
                self.add_vis(p.x, p.z, 1);
            }
            self.spread_vis();
        }
    }

    /// Per-chunk vis cap.
    pub const VIS_CAP: u32 = 10_000;

    /// Adds vis to the chunk holding block position (x, z), clamped to the cap.
    /// Vis held by the chunk column containing world cell (x, z).
    pub fn vis_at(&self, x: i32, z: i32) -> u32 {
        self.vis_pool.get(&(x.div_euclid(16), z.div_euclid(16))).copied().unwrap_or(0)
    }

    pub fn add_vis(&mut self, x: i32, z: i32, amount: u32) {
        let k = (x.div_euclid(16), z.div_euclid(16));
        let v = self.vis_pool.get(&k).copied().unwrap_or(0).saturating_add(amount);
        self.vis_pool.insert(k, v.min(Self::VIS_CAP));
    }

    /// Every 16th tick an eighth of each chunk's gap to its four face neighbours moves
    /// across, at most 64 pools per pass. Fixed order, no clock.
    pub fn spread_vis(&mut self) {
        self.vis_tick = self.vis_tick.wrapping_add(1);
        if self.vis_tick % 16 != 0 || self.vis_pool.is_empty() {
            return;
        }
        let keys: Vec<(i32, i32)> = self.vis_pool.keys().copied().take(64).collect();
        let mut delta: std::collections::BTreeMap<(i32, i32), i64> = Default::default();
        for k in keys {
            let mine = self.vis_pool.get(&k).copied().unwrap_or(0) as i64;
            for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let nk = (k.0 + dx, k.1 + dz);
                let theirs = self.vis_pool.get(&nk).copied().unwrap_or(0) as i64;
                let flow = (mine - theirs) / 8;
                if flow > 0 {
                    *delta.entry(k).or_insert(0) -= flow;
                    *delta.entry(nk).or_insert(0) += flow;
                }
            }
        }
        for (k, d) in delta {
            let v = (self.vis_pool.get(&k).copied().unwrap_or(0) as i64 + d).max(0) as u32;
            if v == 0 {
                self.vis_pool.remove(&k);
            } else {
                self.vis_pool.insert(k, v);
            }
        }
    }

    /// Formed blast furnaces whose shells touch share heat: a quarter of the
    /// gap moves from the hotter to the cooler neighbour each tick.
    fn share_furnace_heat(&mut self, size: i32) {
        // Adjacent formed coke ovens share heat the same way, never across kinds.
        let mut hearths: Vec<(IVec3, u32)> = self
            .nodes
            .iter()
            .filter(|(_, n)| matches!(n.kind, Kind::BlastFurnace | Kind::CokeOven) && n.formed)
            .map(|(p, n)| (*p, temperature(n)))
            .collect();
        hearths.sort_by_key(|(p, _)| (p.x, p.y, p.z));
        let mut delta = vec![0i32; hearths.len()];
        for i in 0..hearths.len() {
            for j in i + 1..hearths.len() {
                let d = (hearths[i].0 - hearths[j].0).abs();
                if d.x.max(d.z) > 3 * size || d.y > size {
                    continue;
                }
                let same = |a: IVec3, b: IVec3| self.nodes.get(&a).map(|n| n.kind) == self.nodes.get(&b).map(|n| n.kind);
                if !same(hearths[i].0, hearths[j].0) {
                    continue;
                }
                let flow = (hearths[i].1 as i32 - hearths[j].1 as i32) / 4;
                delta[i] -= flow;
                delta[j] += flow;
            }
        }
        for ((p, _), d) in hearths.iter().zip(delta) {
            if let Some(n) = self.nodes.get_mut(p) {
                n.burn = (temperature(n) as i32 + d).clamp(AMBIENT_C as i32, BLAST_MAX_C as i32) as u32;
            }
        }
    }
}

fn cool(n: &mut Node, by: u32) {
    n.burn = n.burn.saturating_sub(by).max(AMBIENT_C);
}

/// Hearth byproducts come from the process row, like electrical processors.
fn side_blocked(n: &Node, process: recipes::Process) -> bool {
    process.byproduct.is_some_and(|(side, amount)| n.output[side] + amount > CAPACITY)
}

fn add_byproduct(n: &mut Node, process: recipes::Process) {
    if let Some((side, amount)) = process.byproduct {
        n.output[side] += amount;
    }
}

fn coke_oven(n: &mut Node, size: i32, automation: bool) {
    if super::industry::blocked(n) { n.status = "Exhaust blocked"; return; }
    if !n.formed {
        cool(n, 8);
        n.status = if n.enabled { "Incomplete shell" } else { "Paused" };
        return;
    }
    if !n.enabled {
        cool(n, 4);
        return;
    }
    let recipe = n.recipe.unwrap_or(n.mode as usize);
    // Oil modes (parity A10-11) hold a started batch until automation is back on.
    if recipe >= super::petroleum::OIL_OVEN_RECIPES && !automation {
        cool(n, 4);
        n.status = "Automation off";
        return;
    }
    let Some(process) = recipes::process(Kind::CokeOven, recipe) else {
        n.status = "Needs recipe";
        return;
    };
    let charged = n.recipe.is_some() || process.ready(n, size);
    // A charged oven heats itself by partially burning the charge's volatiles.
    if charged {
        n.burn = (temperature(n) + 15).min(COKE_OVEN_MAX_C);
    } else {
        cool(n, 3);
    }
    if !charged {
        n.status = match recipe {
            0 => "Needs coal",
            1 => "Needs cordwood",
            2 => "Needs crude oil",
            3 => "Needs heavy oil and hydrogen",
            _ => "Needs light oil and coal",
        };
        return;
    }
    if temperature(n) < working_temperature(n.kind, recipe as u32) {
        n.status = "Heating";
        return;
    }
    let (out, amount) = process.output;
    if n.output[out] + amount > CAPACITY || side_blocked(n, process) {
        n.status = "Output blocked";
        return;
    }
    if n.recipe.is_none() {
        let mut charge = 0;
        for (i, count) in process.inputs {
            n.input[i] -= count;
            charge += count;
        }
        if let Some((material, count)) = process.block_cost(size) {
            n.blocks.input[material.index()] -= count;
            charge += 64;
        }
        super::industry::produce(n, charge);
        n.recipe = Some(recipe);
        n.progress = 0;
    }
    // Shared heat from a neighbouring oven (100C over working) adds a step.
    let hot = temperature(n) >= working_temperature(n.kind, recipe as u32) + 100;
    let bonuses = [engine_core::modifiers::Effect { stat: "progress".into(), add: hot as u32 as f32, multiply: 1.0 }];
    n.progress += engine_core::modifiers::evaluate("progress", 1.0, bonuses.iter()).round().max(1.0) as u32;
    n.status = "Coking";
    if n.progress >= process.ticks {
        n.output[out] += amount;
        add_byproduct(n, process);
        n.progress = 0;
        n.recipe = None;
    }
}

/// Blast furnace steelmaking mode; its batches grade by carbon and heat history.
pub const STEEL_MODE: u32 = 1;
/// Steel units per batch that fall back to iron for each tick the charge sat
/// below working heat, and for each tick it ran over a coke-rich bed.
pub const STEEL_CHILL_LOSS: u32 = 4;
pub const STEEL_RICH_LOSS: u32 = 2;
/// Coke units in the bed above which the charge over-carburizes: more than
/// three further batch charges. A full-speed bed alone must not spoil steel.
pub const STEEL_RICH_BED: u32 = 96;
const HISTORY_CAP: u32 = 0x3fff;

/// The controller's saved `target` word holds the pending steel batch's
/// history: chilled ticks in the low 16 bits, coke-rich ticks above them.
pub fn steel_history(n: &Node) -> (u32, u32) {
    (n.target & 0xffff & HISTORY_CAP, (n.target >> 16) & HISTORY_CAP)
}

fn note_steel(n: &mut Node, grading: bool, chilled: bool, rich: bool) {
    if !grading || n.recipe != Some(STEEL_MODE as usize) {
        return;
    }
    let (c, r) = steel_history(n);
    let c = (c + u32::from(chilled)).min(HISTORY_CAP);
    let r = (r + u32::from(rich)).min(HISTORY_CAP);
    n.target = c | (r << 16);
}

/// Steel and iron units from a finished steel batch of `amount` units.
pub fn steel_grade(history: (u32, u32), amount: u32) -> (u32, u32) {
    let off = (history.0 * STEEL_CHILL_LOSS + history.1 * STEEL_RICH_LOSS).min(amount);
    (amount - off, off)
}

fn blast_furnace(n: &mut Node, grading: bool) {
    if super::industry::blocked(n) { n.status = "Exhaust blocked"; return; }
    if !n.formed {
        cool(n, 12);
        note_steel(n, grading, true, false);
        n.status = if n.enabled { "Incomplete shell" } else { "Paused" };
        return;
    }
    if !n.enabled {
        cool(n, 6);
        note_steel(n, grading, true, false);
        return;
    }
    let Some(process) = recipes::process(Kind::BlastFurnace, n.mode as usize) else {
        n.status = "Needs recipe";
        return;
    };
    let (out, amount) = process.output;
    let graded = grading && n.mode == STEEL_MODE;
    if n.output[out] + amount > CAPACITY || side_blocked(n, process)
        || (graded && n.output[8] + amount > CAPACITY)
    {
        cool(n, 10);
        n.status = "Output blocked";
        return;
    }
    let coke_charge = if n.recipe.is_none() { process.inputs[1].1 } else { 0 };
    if n.recipe.is_none() && !process.ready(n, 1) {
        cool(n, 10);
        n.status = if n.input[COKE] < coke_charge { "Needs coke" } else { "Needs charge" };
        return;
    }
    // Heat can use surplus coke only. The pending batch keeps its charge.
    let fuelled = n.input[COKE] > coke_charge;
    if fuelled {
        n.burn = (temperature(n) + 25).min(BLAST_MAX_C);
        n.work_clock += 0.25;
        if n.work_clock >= 2.0 {
            n.work_clock -= 2.0;
            n.input[COKE] -= 1;
            super::industry::produce(n, 1);
        }
    } else {
        cool(n, 10);
    }
    if temperature(n) < working_temperature(Kind::BlastFurnace, n.mode) {
        note_steel(n, grading, true, false);
        n.status = if fuelled { "Heating" } else { "Needs coke" };
        return;
    }
    if n.recipe.is_none() {
        for &(i, k) in &process.inputs {
            n.input[i] -= k;
            if i == super::COKE {super::industry::produce(n,k);}
        }
        n.recipe = Some(n.mode as usize);
        n.progress = 0;
        if n.mode == STEEL_MODE {
            n.target = 0;
        }
    }
    // Throughput scales with stored fuel: a deep coke bed smelts faster,
    // but a steel charge over it picks up excess carbon.
    let rich = n.input[COKE] > STEEL_RICH_BED;
    note_steel(n, grading, false, rich);
    // Heat well above working temperature (own fuel or shared from a
    // neighbour) adds one more step per tick.
    let hot = temperature(n) >= working_temperature(Kind::BlastFurnace, n.mode) + 200;
    // Coke bed and heat bonuses stack through the shared modifier evaluator.
    let bonuses = [
        engine_core::modifiers::Effect { stat: "progress".into(), add: (n.input[COKE] / 16).min(2) as f32, multiply: 1.0 },
        engine_core::modifiers::Effect { stat: "progress".into(), add: hot as u32 as f32, multiply: 1.0 },
    ];
    n.progress += engine_core::modifiers::evaluate("progress", 1.0, bonuses.iter()).round().max(1.0) as u32;
    n.status = "Smelting";
    if n.progress >= process.ticks {
        if n.recipe == Some(STEEL_MODE as usize) && grading {
            let (steel, iron) = steel_grade(steel_history(n), amount);
            n.output[out] += steel;
            n.output[8] += iron;
            n.target = 0;
            if iron > 0 {
                n.status = "Off-Grade";
            }
        } else {
            n.output[out] += amount;
        }
        add_byproduct(n, process);
        n.progress = 0;
        n.recipe = None;
    }
}

const ALTARS_RON: &str = include_str!("../../../../../assets/altars.ron");

#[derive(serde::Deserialize)]
struct AltarCell {
    offset: (i32, i32, i32),
    piece: String,
}
#[derive(serde::Deserialize)]
struct AltarTier {
    tier: u32,
    cells: Vec<AltarCell>,
    #[serde(default)]
    rune_cost: u32,
    #[serde(default)]
    burst: engine_content::spells::BurstMod,
}

/// Rune pieces spent to upgrade to `tier`, and the cumulative burst modifier
/// granted by all tiers up to it (one stacking rule: BurstMod::stack).
pub fn altar_upgrade(tier: u32) -> (u32, engine_content::spells::BurstMod) {
    let mut rows: Vec<AltarTier> = ron::from_str(ALTARS_RON).unwrap_or_default();
    rows.sort_by_key(|r| r.tier);
    let mut m = engine_content::spells::BurstMod::default();
    let mut cost = 0;
    let mut effects = Vec::new();
    for r in rows.iter().filter(|r| r.tier <= tier) {
        m = m.stack(r.burst);
        effects.push(engine_core::modifiers::Effect { stat: "damage".into(), add: 0.0, multiply: r.burst.damage_mul });
        effects.push(engine_core::modifiers::Effect { stat: "speed".into(), add: 0.0, multiply: r.burst.speed_mul });
        effects.push(engine_core::modifiers::Effect { stat: "spread".into(), add: r.burst.spread_add, multiply: 1.0 });
        effects.push(engine_core::modifiers::Effect { stat: "pellets".into(), add: r.burst.extra_pellets as f32, multiply: 1.0 });
        if r.tier == tier {
            cost = r.rune_cost;
        }
    }
    // Multipliers resolve through the shared evaluator used by tools and bindings.
    m.damage_mul = engine_core::modifiers::evaluate("damage", 1.0, effects.iter());
    m.speed_mul = engine_core::modifiers::evaluate("speed", 1.0, effects.iter());
    m.spread_add = engine_core::modifiers::evaluate("spread", 0.0, effects.iter());
    m.extra_pellets = engine_core::modifiers::evaluate("pellets", 0.0, effects.iter()).round().max(0.0) as u32;
    (cost, m)
}

/// First cell of an altar tier layout that does not hold its required piece.
/// `piece_at` names the piece at a world cell (None if empty). Returns None
/// when the layout is complete or the tier is unknown. Lets the overview show
/// invalid geometry before activation.
pub fn altar_tier_check(tier: u32, origin: IVec3, size: i32, piece_at: impl Fn(IVec3) -> Option<String>) -> Option<(IVec3, String)> {
    let rows: Vec<AltarTier> = ron::from_str(ALTARS_RON).unwrap_or_default();
    let row = rows.iter().find(|r| r.tier == tier)?;
    for c in &row.cells {
        let p = origin + IVec3::new(c.offset.0, c.offset.1, c.offset.2) * size;
        if piece_at(p).as_deref() != Some(c.piece.as_str()) {
            return Some((p, c.piece.clone()));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(kind: Kind, into: IVec3) -> (Factory, IVec3) {
        let mut f = Factory::default();
        let p = IVec3::new(0, 10, 0);
        f.nodes.insert(p, Node::new(kind));
        for c in shell(kind, p, into, 1) {
            f.nodes.insert(c, Node::new(brick_kind(kind).unwrap()));
        }
        (f, p)
    }

    #[test]
    fn complete_shells_form_in_any_orientation() {
        for into in HORIZONTAL {
            for kind in [Kind::CokeOven, Kind::BlastFurnace] {
                let (mut f, p) = build(kind, into);
                f.form_multiblocks(1);
                assert!(f.nodes[&p].formed, "{kind:?} {into}");
                assert_eq!(f.nodes[&p].facing, -into);
            }
        }
    }

    #[test]
    fn a_missing_brick_breaks_the_shell() {
        let (mut f, p) = build(Kind::CokeOven, IVec3::X);
        let gone = shell(Kind::CokeOven, p, IVec3::X, 1)[5];
        f.nodes.remove(&gone);
        f.form_multiblocks(1);
        assert!(!f.nodes[&p].formed);
        assert_eq!(f.nodes[&p].structure, (25, 26));
    }

    #[test]
    fn coke_oven_turns_coal_into_coke_and_creosote() {
        let (mut f, p) = build(Kind::CokeOven, IVec3::Z);
        f.form_multiblocks(1);
        f.nodes.get_mut(&p).unwrap().input[3] = 128;
        for _ in 0..400 {
            f.run_multiblocks(1);
        }
        let n = &f.nodes[&p];
        assert_eq!(n.output[COKE], 128);
        let (side, per_batch) = recipes::process(Kind::CokeOven, 0).unwrap().byproduct.unwrap();
        assert_eq!(side, crate::world::factory::CREOSOTE);
        assert_eq!(n.output[side], 2 * per_batch);
        assert_eq!(n.input[3], 0);
    }

    #[test]
    fn blast_furnace_needs_heat_before_it_smelts_iron() {
        let (mut f, p) = build(Kind::BlastFurnace, IVec3::NEG_X);
        f.form_multiblocks(1);
        let n = f.nodes.get_mut(&p).unwrap();
        n.input[2] = 128;
        n.input[COKE] = 128;
        f.run_multiblocks(1);
        assert_eq!(f.nodes[&p].status, "Heating");
        assert_eq!(f.nodes[&p].output[8], 0);
        assert!(temperature(&f.nodes[&p]) < 1500);
        for _ in 0..600 {
            f.run_multiblocks(1);
            if f.nodes[&p].output[8] > 0 { break; }
        }
        let n = &f.nodes[&p];
        assert_eq!(n.output[8], 192);
        assert_eq!(n.input[2], 0);
        assert!(temperature(n) >= 1500);
        let (hot, coke) = (temperature(n), n.input[COKE]);
        f.run_multiblocks(1);
        assert_eq!(temperature(&f.nodes[&p]), hot.saturating_sub(10).max(AMBIENT_C));
        for _ in 0..600 { f.run_multiblocks(1); }
        let n = &f.nodes[&p];
        assert_eq!(temperature(n), AMBIENT_C);
        assert_eq!((n.output[8], n.input[COKE]), (192, coke));
        assert!(n.recipe.is_none());
    }
}
