//! Library and installation requests from the UI, and the review fixture.
use super::{Action, Bay, BLANK, COPPER, COPPER_PER_BILL, MAX_PARTS, MAX_PROJECTS, MAX_REVISIONS, registry};
use crate::fast_hash::FastMap;
use crate::world::factory::Node;
use crate::world::factory::extraction::WATER_CAPACITY;
use engine_chip::fab::{Material, Provenance};
use engine_chip::library::ReleaseError;
use glam::IVec3;
use std::sync::Arc;

/// Player mana the wand spends per ritual-machine run.
const RITUAL_MANA_COST: f32 = 5.0;

impl Bay {
    pub fn action(&mut self, nodes: &FastMap<IVec3, Node>, action: Action, pay: impl FnOnce(&[(usize, u32)]) -> bool) -> String {
        let registry = registry();
        match action {
            Action::SetOrder { .. } | Action::FeedOrder(_) | Action::ClearOrder(_) | Action::MoveOrder { .. } => "Fabricator Required".into(),
            Action::Manufacture { .. } | Action::ResumeLot { .. } | Action::MoveBatch { .. } => "Fabricator Required".into(),
            Action::NewProject(_, _) if self.library.projects.len() >= MAX_PROJECTS => "Project Limit".into(),
            Action::Release { .. } if self.library.revisions.len() >= MAX_REVISIONS => "Revision Limit".into(),
            Action::Prototype(_) | Action::StartLot { .. } if self.library.stock.len() + self.installed.len() >= MAX_PARTS => "Part Limit".into(),
            Action::NewProject(_, design) | Action::SaveDraft { design, .. } | Action::Release { design, .. }
                if design.sane(registry).is_err() =>
            {
                "Invalid Design".into()
            }
            Action::Scrap(serial) => {
                if Arc::make_mut(&mut self.library).scrap(serial) { "Part Scrapped".into() } else { String::new() }
            }
            Action::NewProject(name, design) => {
                Arc::make_mut(&mut self.library).add_project(&name, design);
                format!("Project {name}")
            }
            Action::SaveDraft { project, design } => {
                match Arc::make_mut(&mut self.library).edit(project, |d| *d = design) {
                    Some(()) => "Draft Saved".into(),
                    None => "No Such Project".into(),
                }
            }
            Action::Release { project, design, generation } => {
                let library = Arc::make_mut(&mut self.library);
                if library.project(project).is_none_or(|p| p.generation != generation) {
                    return "Draft Changed: Reopen".into();
                }
                library.edit(project, |d| *d = design);
                let g = library.project(project).map_or(0, |p| p.generation);
                match library.release(registry, project, g) {
                    Ok(id) => library.revision(id).map_or_else(String::new, |r| format!("Revision {} Released", r.letter())),
                    Err(ReleaseError::Failed(e)) => format!("Release Failed: {}", e.first().cloned().unwrap_or_default()),
                    Err(e) => format!("Release Failed: {e:?}"),
                }
            }
            Action::Prototype(revision) => {
                let Some(bill) = self.library.bill(revision) else { return "No Such Revision".into() };
                if !pay(&[BLANK, (COPPER, bill * COPPER_PER_BILL)]) {
                    return "Missing Materials".into();
                }
                match Arc::make_mut(&mut self.library).package(revision, Provenance::Prepared) {
                    Some(serial) => format!("Prototype #{serial}"),
                    None => "No Such Revision".into(),
                }
            }
            Action::StartLot { revision, lab } => {
                let Some(bill) = self.library.lot_bill(registry, revision, &lab) else { return "No Such Revision".into() };
                if self.library.lots.len() >= engine_chip::foundry::MAX_LOTS {
                    return "Lot Limit".into();
                }
                if !pay(&resources(&bill)) {
                    return "Missing Materials".into();
                }
                let now = self.now;
                match Arc::make_mut(&mut self.library).start_lot(registry, revision, &lab, now) {
                    Ok(id) => format!("Lot {id} Started"),
                    Err(e) => e.into(),
                }
            }
            Action::Install(p, serial) => match self.install(nodes, p, serial) {
                Ok(()) => "Controller Installed".into(),
                Err(e) => e.into(),
            },
            Action::Remove(p) => if self.remove(p) { "Controller Removed".into() } else { String::new() },
            Action::Reset(p) => {
                self.reset(p);
                "Controller Reset".into()
            }
            Action::Thresholds(p, lower, upper) => {
                self.set_thresholds(p, lower, upper);
                String::new()
            }
        }
    }
}

/// A chip library or installation request from the UI. Prototypes are built
/// at a workbench from the pack's materials.
pub fn chip_action(world: &mut crate::world::World, player: glam::Vec3, action: Action) {
    // GAME_DESIGN §6.3: a magic-only world refuses chip work once per action.
    if world.rules.systems.discipline() == crate::world::systems::Discipline::MagicOnly {
        world.expedition.say("Powered machines do not run in this world.");
        return;
    }
    if matches!(action, Action::SetOrder { .. } | Action::FeedOrder(_) | Action::ClearOrder(_) | Action::MoveOrder { .. }) {
        super::orders::action(world, player, action);
        return;
    }
    if matches!(action, Action::Manufacture { .. } | Action::ResumeLot { .. } | Action::MoveBatch { .. } | Action::StartLot { .. } | Action::Prototype(_)) {
        production_action(world, player, action);
        return;
    }
    let prototype = matches!(action, Action::Prototype(_) | Action::StartLot { .. });
    if prototype && !super::super::at_bench(world, player) {
        world.expedition.say("Workbench Required");
        return;
    }
    let (factory, expedition) = (&mut world.factory, &mut world.expedition);
    let message = factory.chips.action(&factory.nodes, action, |cost| expedition.pay(cost));
    if prototype {
        world.reconcile_legacy_to_inventory();
    }
    if !message.is_empty() {
        world.expedition.say(message);
    }
}

fn production_action(world: &mut crate::world::World, player: glam::Vec3, action: Action) {
    use super::production::{PoweredLot, lot_capacity};
    let explicit = match action { Action::Manufacture { site, .. } | Action::ResumeLot { site, .. } | Action::MoveBatch { site, .. } => Some(site), _ => super::super::fabrication_site(world, player) };
    let site = world.factory.nodes.iter().filter(|(p, n)| n.kind == super::super::Kind::Fabricator
        && super::super::near(world, **p, player) && explicit.is_none_or(|q| **p == q))
        .map(|(p, _)| *p).min_by_key(|p| (p.x, p.y, p.z));
    let Some(site) = site else { world.expedition.say("Nearby Fabricator Required"); return };
    let k = (site.x, site.y, site.z);
    if matches!(action, Action::Manufacture { .. }) && world.rules.systems.enabled("automation") {
        let seqs = super::sequence::sequences();
        if let Some(seq) = seqs.iter().find(|s| s.id == "compact_process") {
            let mut stock = 1;
            let enabled = world.factory.nodes.get(&site).is_none_or(|n| n.enabled);
            let input_ready = match action {
                Action::Manufacture { recipe, .. } => super::production::OPERATIONS.get(recipe as usize).is_none_or(|op| {
                    let mut paid = world.inventory.clone();
                    op.raw.iter().all(|&(item, n)| paid.remove_item(item, n))
                }),
                _ => true,
            };
            let c = super::sequence::Conditions { input_ready, powered: enabled, output_room: !world.factory.chips.production.owns(k),
                sigil_attuned: world.rules.systems.enabled("rituals") && world.adventure.mana >= RITUAL_MANA_COST, ..Default::default() };
            if let (_, Some(msg)) = super::sequence::advance(seq, 0, &mut stock, c) { world.expedition.say(msg); return; }
            // Manaweaving: the wand feeds the ritual machine, spending mana per run.
            if c.sigil_attuned { world.adventure.mana -= RITUAL_MANA_COST; }
        }
        // Reactor containment lead: hint only, never blocks the run.
        if let (Some(seq), Action::Manufacture { recipe, .. }) = (seqs.iter().find(|s| s.id == "reactor_containment"), &action) {
            let recipe = *recipe;
            let c = super::sequence::Conditions { powered: world.factory.nodes.get(&site).is_none_or(|n| n.enabled),
                research_met: world.factory.chips.production.demonstrated(recipe, 3), ..Default::default() };
            let mut stock = 0;
            if let (_, Some(msg)) = super::sequence::advance(seq, 0, &mut stock, c) { world.expedition.say(msg); }
            else if world.rules.systems.enabled("forcefields") {
                // Third step: a forcefield must hold heat at the site (no-op with the field system off).
                let c = super::sequence::Conditions { contained: super::super::forcefield::contained(world, site, crate::world::factory::forcefield::Filter::Heat), ..Default::default() };
                if let (_, Some(msg)) = super::sequence::advance(seq, 2, &mut stock, c) { world.expedition.say(msg); }
            }
        }
        // Golem material worker: haul sequence gates on powered site and free output.
        if let (true, Some(seq)) = (world.rules.systems.enabled("magic"), seqs.iter().find(|s| s.id == "golem_haul")) {
            let c = super::sequence::Conditions { input_ready: true, powered: true,
                output_room: !world.factory.chips.production.owns(k), ..Default::default() };
            let mut stock = 1;
            if let (_, Some(msg)) = super::sequence::advance(seq, 0, &mut stock, c) { world.expedition.say(msg); }
            // Job claim for this site's haul; per-call map until a persistent job-map owner exists.
            let job = (site.x as u32) ^ (site.y as u32).rotate_left(11) ^ (site.z as u32).rotate_left(22);
            let worker = job.wrapping_mul(2654435761) | 1;
            let claimed = super::sequence::claim_job(&mut world.factory.chips.jobs, job, worker, 0, 0);
            if let Err(msg) = claimed { world.expedition.say(msg); }
            // Claim persists in the chips job map while output is blocked; freed on delivery.
            if c.output_room { super::sequence::release_jobs(&mut world.factory.chips.jobs, worker); }
        }
        // Ordered buffer: move one input into the buffer, then place it; hint only.
        {
            use super::sequence::BufferOp;
            let (mut src, mut buf, mut dst) = (1u32, 0u32, 0u32);
            let room = u32::from(!world.factory.chips.production.owns(k));
            if let Some(msg) = super::sequence::run_buffer_atomic(&[BufferOp::Move, BufferOp::Place], &mut src, &mut buf, &mut dst, room) {
                world.expedition.say(msg);
            }
        }
        // Activation crystal: mana level (0-15) feeds the comparator snapshot.
        if world.rules.systems.enabled("magic") {
            let mana = world.adventure.mana.clamp(0.0, 15.0) as u8;
            // Second input: fabricator room (0 busy, 1 free), snapshotted in cell-id order.
            let room = u8::from(!world.factory.chips.production.owns(k));
            let (fired, level) = activate(&[(1, room), (0, mana)], 1);
            if fired.is_empty() { world.expedition.say("Activation crystal: no charge".to_string()); }
            else { world.expedition.say(format!("Activation crystal: signal {level} of 15")); }
        }
    }
    let bay = &mut world.factory.chips;
    let result: Result<(), &'static str> = (|| {
        match action {
            Action::MoveBatch { from, .. } => {
                if bay.production.owns(k) { return Err("Fabricator Busy"); }
                let p = Arc::make_mut(&mut bay.production);
                let job = p.jobs.iter_mut().find(|j| j.site == (from.x, from.y, from.z)).ok_or("No Such Batch")?;
                job.site = k;
                Ok(())
            }
            Action::Manufacture { recipe, .. } => {
                Arc::make_mut(&mut bay.production).start(k, recipe, &mut world.inventory)
            }
            Action::ResumeLot { lot, .. } => {
                if bay.production.owns(k) { return Err("Fabricator Busy"); }
                if let Some(binding) = Arc::make_mut(&mut bay.production).lots.iter_mut().find(|p| p.id == lot) {
                    binding.site = k;
                    return Ok(());
                }
                let wafer = bay.library.lots.iter().find(|l| l.id == lot).ok_or("No Such Lot")?;
                if wafer.records.last().is_some_and(|r| r.kind == engine_chip::fab::StepKind::Package) { return Err("Lot Complete"); }
                let reserved = lot_capacity(&bay.library, wafer.revision).ok_or("Invalid Revision")?;
                if reserved == 0 { return Err("Die Exceeds Wafer"); }
                let total = bay.library.stock.len() + bay.installed.len() + bay.production.lots.iter().map(|p| p.reserved).sum::<usize>();
                if total + reserved > MAX_PARTS { return Err("Part Limit"); }
                let clock = bay.now.min(wafer.busy_until.saturating_sub(1));
                Arc::make_mut(&mut bay.production).lots.push(PoweredLot { id: lot, site: k, clock, credit: 0, reserved });
                Ok(())
            }
            Action::StartLot { revision, lab } => start_powered_lot(bay, k, revision, &lab),
            Action::Prototype(revision) => start_powered_lot(bay, k, revision, "bench"),
            _ => unreachable!(),
        }
    })();
    let message = result.err().unwrap_or("Batch Queued");
    world.sync_from_inventory();
    world.expedition.say(message);
}

fn start_powered_lot(bay: &mut Bay, site: super::Key, revision: u32, lab: &str) -> Result<(), &'static str> {
    use super::production::{Production, PoweredLot, lot_capacity};
    if bay.production.owns(site) { return Err("Fabricator Busy"); }
    let bill = bay.library.lot_bill(registry(), revision, lab).ok_or("Invalid Revision")?;
    let supplies = Production::bill(&bill);
    if !bay.production.available(&supplies) { return Err("Missing Lab Stock"); }
    let reserved = lot_capacity(&bay.library, revision).ok_or("Invalid Revision")?;
    if reserved == 0 { return Err("Die Exceeds Wafer"); }
    if bay.library.stock.len() + bay.installed.len() + bay.production.lots.iter().map(|p| p.reserved).sum::<usize>() + reserved > MAX_PARTS {
        return Err("Part Limit");
    }
    // Validate and start on a copy before committing stock consumption.
    let mut library = (*bay.library).clone();
    let id = library.start_lot(registry(), revision, lab, bay.now)?;
    let production = Arc::make_mut(&mut bay.production);
    for (s, n) in supplies { production.stock[s as usize] -= n; }
    production.lots.push(PoweredLot { id, site, clock: bay.now, credit: 0, reserved });
    bay.library = Arc::new(library);
    Ok(())
}

/// Review fixture (VOXEL_REVIEW_FOCUS=pump or pile): both presets and a
/// Heat Guard Sentinel released; a Twin Watch in the pump, the Heat Guard in
/// the pile, a Sentinel in stock, the tank at 20%.
pub fn review_fixture(world: &mut crate::world::World, pump: IVec3, tank: IVec3, pile: IVec3) {
    let f = &mut world.factory;
    let mut guard = engine_chip::presets::sentinel(registry());
    guard.name = "Rod Guard".into();
    guard.firmware.task = engine_chip::firmware::Task::HeatGuard;
    for design in [engine_chip::presets::sentinel(registry()), engine_chip::presets::twin_watch(registry()), guard] {
        let lib = Arc::make_mut(&mut f.chips.library);
        let project = lib.add_project(&design.name.clone(), design);
        if let Ok(rev) = lib.release(registry(), project, 0) {
            lib.package(rev, Provenance::Prepared);
        }
    }
    if let Some(n) = f.nodes.get_mut(&pump) {
        n.energy = 64;
    }
    if let Some(n) = f.nodes.get_mut(&tank) {
        n.water = WATER_CAPACITY / 5;
    }
    // Twin Watch lots: one finished on the open bench (its wafer map is
    // binned), then one in the clean hood 100 s into the route.
    let lib = Arc::make_mut(&mut f.chips.library);
    let done = 120 * 600;
    if lib.start_lot(registry(), 2, "bench", 0).is_ok() {
        lib.advance_lots(registry(), done);
    }
    if lib.start_lot(registry(), 2, "clean", done).is_ok() {
        lib.advance_lots(registry(), done + 120 * 100);
    }
    f.chips.now = done + 120 * 100;
    let _ = f.chips.install(&f.nodes, pump, 2);
    if let Some(n) = f.nodes.get_mut(&pile) {
        n.energy = n.energy.max(64);
        n.progress = 620;
    }
    let _ = f.chips.install(&f.nodes, pile, 3);
}


/// Activation crystal: inputs are snapshotted once per tick as `(cell id, level)`.
/// Cells are ordered by id, so input order never changes the result. Returns the
/// ordered fired cell ids and the comparator level (0-15, summed and clamped).
pub fn activate(snapshot: &[(u32, u8)], threshold: u8) -> (Vec<u32>, u8) {
    let mut cells: Vec<(u32, u8)> = snapshot.to_vec();
    cells.sort_unstable();
    let fired = cells.iter().filter(|c| c.1 >= threshold.max(1)).map(|c| c.0).collect();
    let level = cells.iter().map(|c| u32::from(c.1.min(15))).sum::<u32>().min(15) as u8;
    (fired, level)
}

/// Gameplay exchange for prepared fabrication supplies. These costs do not
/// model chemical synthesis: resonant crystal is not semiconductor-grade
/// silicon, tin dust is not an implant dopant, and coal is not process gas.
/// Typed purification, reagents and utility delivery remain separate work.
pub fn resources(bill: &[(Material, u32)]) -> Vec<(usize, u32)> {
    let mut out: Vec<(usize, u32)> = Vec::new();
    for &(m, n) in bill {
        let (r, per) = match m {
            Material::Wafer => (5, 64),
            Material::MaskBlank => (5, 16),
            Material::Resist => (21, 8),
            Material::Solvent => (21, 4),
            Material::Dopant => (10, 8),
            Material::Gas => (3, 8),
            Material::Metal => (COPPER, 8),
            Material::Filter => (15, 8),
        };
        match out.iter_mut().find(|(i, _)| *i == r) {
            Some((_, c)) => *c += n * per,
            None => out.push((r, n * per)),
        }
    }
    out
}
