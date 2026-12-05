//! Bounded public ephemeris forecasts. Cached presentation is never authority
//! for a live uplink or a paid receiver action.
use super::{DayNightCycle, calendar, megastructures::{self, Kind}};
use crate::world::World;
use glam::{IVec3, Vec3};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[derive(Clone)]
pub struct Forecast {
    pub kind: Kind,
    pub opens: f64,
    pub closes: f64,
    pub peak_degrees: f32,
}
pub(super) struct Cache {
    seed: u32,
    observer: IVec3,
    bucket: u64,
    origin: f64,
    minute: usize,
    entries: Vec<Forecast>,
    active: [Option<Forecast>;4],
    done: [bool;4],
}
impl Cache {
    fn complete(&self)->bool {self.minute>1440 || self.done.iter().all(|v|*v)}
}
/// Samples per refresh when the deterministic budget is on (no clock reads).
pub const CHART_SAMPLES_PER_STEP: usize = 8;
static DETERMINISTIC_CHART_BUDGET: AtomicBool = AtomicBool::new(false);
/// Switch the chart refresh to a fixed sample count; default off.
pub fn set_deterministic_chart_budget(on: bool) {DETERMINISTIC_CHART_BUDGET.store(on, Ordering::Relaxed);}
/// (deterministic flag, samples per refresh when it is on); read-only.
pub fn chart_budget_state() -> (bool, usize) {(DETERMINISTIC_CHART_BUDGET.load(Ordering::Relaxed), CHART_SAMPLES_PER_STEP)}
/// Pass evaluations per refresh when `orbital_pass_unit_budget` is on.
pub const PASS_UNITS_PER_CALL: usize = 64;
static ORBITAL_PASS_UNIT_BUDGET: AtomicBool = AtomicBool::new(false);
static PASSES_EVALUATED: AtomicU64 = AtomicU64::new(0);
static PASSES_DEFERRED: AtomicU64 = AtomicU64::new(0);
/// Counted pass budget, no clock reads; default off keeps the timed path.
/// Also on when the `VOXEL_ORBITAL_PASS_UNIT_BUDGET` dev switch is set.
pub fn set_orbital_pass_unit_budget(on: bool) {ORBITAL_PASS_UNIT_BUDGET.store(on, Ordering::Relaxed);}
/// The saved-preference flag alone (without the dev switch).
pub fn orbital_pass_unit_flag() -> bool {ORBITAL_PASS_UNIT_BUDGET.load(Ordering::Relaxed)}
pub fn orbital_pass_unit_budget() -> bool {
    ORBITAL_PASS_UNIT_BUDGET.load(Ordering::Relaxed) || crate::dev_switches::is_set("VOXEL_ORBITAL_PASS_UNIT_BUDGET")
}
/// World systems switch (`assets/systems.ron`, default off) for the counted pass budget.
pub const SYSTEM_ID: &str = "deterministic_orbital_passes";
/// The published world's switch; false before any world publishes its systems.
fn system_switch_published() -> bool {
    crate::world::systems::published_some_off() && crate::world::systems::Systems::active().enabled(SYSTEM_ID)
}
/// (evaluated samples, refreshes that ended with work deferred, budget mode).
pub fn pass_stats() -> (u64, u64, &'static str) {
    let mode = if orbital_pass_unit_budget() || system_switch_published() {"units"} else if DETERMINISTIC_CHART_BUDGET.load(Ordering::Relaxed) {"fixed"} else {"timed"};
    (PASSES_EVALUATED.load(Ordering::Relaxed), PASSES_DEFERRED.load(Ordering::Relaxed), mode)
}
static PASS_REFRESHES: AtomicU64 = AtomicU64::new(0);
static PASS_MAX_PER_CALL: AtomicU64 = AtomicU64::new(0);
/// (refresh calls, most evaluations in one call) since the last reset; proves the per-call cap.
pub fn pass_call_stats() -> (u64, u64) {
    (PASS_REFRESHES.load(Ordering::Relaxed), PASS_MAX_PER_CALL.load(Ordering::Relaxed))
}
/// Chart cursor in minutes past the forecast origin (0 when no chart is cached).
pub fn pass_cursor(world:&World) -> u64 {
    world.orbital.pass_cache.borrow().as_ref().map_or(0, |c|c.minute as u64)
}
/// Per-tick quota under the world switch: refreshes that see the same clock moment (one
/// fixed tick) share [`PASS_UNITS_PER_CALL`] evaluations; keyed on calendar bits, no clock read.
static PASS_TICK_KEY: AtomicU64 = AtomicU64::new(u64::MAX);
static PASS_TICK_SPENT: AtomicU64 = AtomicU64::new(0);
static PASS_MAX_PER_TICK: AtomicU64 = AtomicU64::new(0);
/// Distinct clock moments (ticks) that ran a refresh under the world switch since the last reset.
static PASS_TICKS: AtomicU64 = AtomicU64::new(0);
/// (most evaluations in one clock moment, quota per moment, ticks seen, evaluations in the latest tick).
pub fn pass_tick_stats() -> (u64, u64, u64, u64) {
    (PASS_MAX_PER_TICK.load(Ordering::Relaxed), PASS_UNITS_PER_CALL as u64,
        PASS_TICKS.load(Ordering::Relaxed), PASS_TICK_SPENT.load(Ordering::Relaxed))
}
/// Ticks whose evaluations reached the full per-tick quota (the cap held work back) since the last reset.
static PASS_SATURATED_TICKS: AtomicU64 = AtomicU64::new(0);
pub fn pass_saturated_ticks() -> u64 {PASS_SATURATED_TICKS.load(Ordering::Relaxed)}
/// Tick count (from [`pass_tick_stats`]) when the chart in progress started, under the world switch.
static PASS_CHART_START_TICK: AtomicU64 = AtomicU64::new(0);
/// Ticks the latest chart took from start to completion under the world switch (0 until one completes).
static PASS_LAST_CHART_TICKS: AtomicU64 = AtomicU64::new(0);
/// Charts completed under the world switch since the last reset.
static PASS_CHARTS_DONE: AtomicU64 = AtomicU64::new(0);
/// (ticks the latest chart took, charts completed) under the world switch since the last reset.
pub fn pass_chart_ticks() -> (u64, u64) {
    (PASS_LAST_CHART_TICKS.load(Ordering::Relaxed), PASS_CHARTS_DONE.load(Ordering::Relaxed))
}
/// Refreshes made by the fixed-step [`tick`] driver under the world switch since the last reset.
static PASS_TICK_DRIVEN: AtomicU64 = AtomicU64::new(0);
pub fn pass_tick_driven() -> u64 {PASS_TICK_DRIVEN.load(Ordering::Relaxed)}
/// Under the world switch the chart advances from the fixed step, not the frame view.
pub fn tick_driven(world:&World) -> bool {world.rules.systems.enabled(SYSTEM_ID)}
/// Fixed-step driver: one refresh per simulation tick under the world switch, so chart
/// progress no longer follows the frame rate. No-op when the switch is off or no radio.
pub fn tick(world:&World, day:&DayNightCycle, viewer:Vec3) {
    if world.orbital.radio.level==0 || !tick_driven(world) {return;}
    let _=forecast(world, day, viewer);
    PASS_TICK_DRIVEN.fetch_add(1, Ordering::Relaxed);
}
/// The cached chart without refreshing it (empty when none); used by the view under the switch.
pub fn cached(world:&World) -> Vec<Forecast> {
    world.orbital.pass_cache.borrow().as_ref().map_or_else(Vec::new, |c| c.entries.clone())
}
pub fn reset_pass_stats() {
    PASS_TICK_DRIVEN.store(0, Ordering::Relaxed);
    PASS_CHART_START_TICK.store(0, Ordering::Relaxed); PASS_LAST_CHART_TICKS.store(0, Ordering::Relaxed);
    PASS_CHARTS_DONE.store(0, Ordering::Relaxed);
    PASSES_EVALUATED.store(0, Ordering::Relaxed); PASSES_DEFERRED.store(0, Ordering::Relaxed);
    PASS_REFRESHES.store(0, Ordering::Relaxed); PASS_MAX_PER_CALL.store(0, Ordering::Relaxed);
    PASS_TICK_KEY.store(u64::MAX, Ordering::Relaxed); PASS_TICK_SPENT.store(0, Ordering::Relaxed);
    PASS_MAX_PER_TICK.store(0, Ordering::Relaxed); PASS_TICKS.store(0, Ordering::Relaxed);
    PASS_SATURATED_TICKS.store(0, Ordering::Relaxed);
}
/// Seeded FNV-style digest of a chart (kind, window and peak bits); no clock input.
pub fn chart_digest(entries:&[Forecast]) -> u64 {
    entries.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, e| {
        let words=[e.kind as u64, e.opens.to_bits(), e.closes.to_bits(), e.peak_degrees.to_bits() as u64];
        words.iter().fold(h, |h, w| (h ^ w).wrapping_mul(0x100_0000_01b3))
    })
}
/// [`chart_digest`] of the live cached chart (empty chart digest when none), so two
/// launches can compare the same chart after the same refresh count.
pub fn live_chart_digest(world:&World) -> u64 {
    world.orbital.pass_cache.borrow().as_ref().map_or_else(|| chart_digest(&[]), |c| chart_digest(&c.entries))
}
/// Result of [`repeat_check`]: both runs' (evaluated, deferred, refreshes, max_per_call, cursor, digest).
/// `ticks` holds each run's (most evaluations in one tick, ticks seen, saturated ticks, ticks the
/// latest chart took to complete) under the world switch, so `same` also covers chart completion time.
pub struct RepeatCheck { pub runs: [(u64, u64, u64, u64, u64, u64); 2], pub ticks: [(u64, u64, u64, u64); 2] }
impl RepeatCheck { pub fn same(&self) -> bool { self.runs[0] == self.runs[1] && self.ticks[0] == self.ticks[1] } }
/// Runs `calls` refreshes twice from an empty chart with fresh counters and compares
/// counters and digest. The live chart and counters are restored afterwards, so the
/// in-process stand-in for a two-launch comparison leaves no trace. `stepped` drives each
/// run through [`forecast_stepped`] (one fixed tick per call) instead of one clock moment.
pub fn repeat_check(world:&World, day:&DayNightCycle, viewer:Vec3, calls:u64, stepped:bool) -> RepeatCheck {
    repeat_runs(world, day, viewer, calls, stepped, [1, 1])
}
/// Refreshes per fixed tick in the second run of [`frame_rate_check`] (a frame rate above the tick rate).
pub const FRAME_CHECK_REFRESHES: u64 = 4;
/// Steps `ticks` fixed ticks twice: one refresh per tick, then [`FRAME_CHECK_REFRESHES`] per tick,
/// standing in for a slow and a fast frame rate. Under the world switch the per-tick quota should
/// leave the chart identical; see [`RepeatCheck::same_chart`]. Live chart and counters are restored.
pub fn frame_rate_check(world:&World, day:&DayNightCycle, viewer:Vec3, ticks:u64) -> RepeatCheck {
    repeat_runs(world, day, viewer, ticks, true, [1, FRAME_CHECK_REFRESHES])
}
impl RepeatCheck {
    /// Same evaluations, cursor, digest and per-tick stats; refresh and deferred counts may differ.
    pub fn same_chart(&self) -> bool {
        let [a, b]=&self.runs;
        a.0==b.0 && a.4==b.4 && a.5==b.5 && self.ticks[0]==self.ticks[1]
    }
}
fn repeat_runs(world:&World, day:&DayNightCycle, viewer:Vec3, calls:u64, stepped:bool, frames:[u64;2]) -> RepeatCheck {
    let saved_cache=world.orbital.pass_cache.borrow_mut().take();
    let counters=[&PASSES_EVALUATED, &PASSES_DEFERRED, &PASS_REFRESHES, &PASS_MAX_PER_CALL,
        &PASS_TICK_KEY, &PASS_TICK_SPENT, &PASS_MAX_PER_TICK, &PASS_TICKS, &PASS_SATURATED_TICKS,
        &PASS_CHART_START_TICK, &PASS_LAST_CHART_TICKS, &PASS_CHARTS_DONE, &PASS_TICK_DRIVEN];
    let saved: [u64;13]=std::array::from_fn(|i|counters[i].load(Ordering::Relaxed));
    let mut runs=[(0,0,0,0,0,0);2];
    let mut ticks=[(0,0,0,0);2];
    for ((run, tick), per_tick) in runs.iter_mut().zip(ticks.iter_mut()).zip(frames) {
        *world.orbital.pass_cache.borrow_mut()=None;
        reset_pass_stats();
        let entries=if stepped {forecast_stepped_frames(world, day, viewer, calls, per_tick)} else {
            let mut entries=Vec::new();
            for _ in 0..calls { entries=forecast(world, day, viewer); }
            entries
        };
        let (evaluated, deferred, _)=pass_stats();
        let (refreshes, max_per_call)=pass_call_stats();
        *run=(evaluated, deferred, refreshes, max_per_call, pass_cursor(world), chart_digest(&entries));
        let (max_per_tick, _, seen, _)=pass_tick_stats();
        *tick=(max_per_tick, seen, pass_saturated_ticks(), pass_chart_ticks().0);
    }
    *world.orbital.pass_cache.borrow_mut()=saved_cache;
    for (c, v) in counters.iter().zip(saved) { c.store(v, Ordering::Relaxed); }
    RepeatCheck { runs, ticks }
}
/// Fixed simulation step in seconds (120 Hz), used only to step a copied clock.
const FIXED_TICK_SECONDS: f64 = 1.0 / 120.0;
/// Runs `calls` refreshes, stepping a copy of `day` forward one fixed tick before each,
/// so the world switch's per-tick quota resets per call like live play. The live clock is
/// untouched; the step comes from the day length, no clock read.
pub fn forecast_stepped(world:&World, day:&DayNightCycle, viewer:Vec3, calls:u64) -> Vec<Forecast> {
    forecast_stepped_frames(world, day, viewer, calls, 1)
}
/// [`forecast_stepped`] with `per_tick` refreshes at each stepped clock moment (at least one).
fn forecast_stepped_frames(world:&World, day:&DayNightCycle, viewer:Vec3, calls:u64, per_tick:u64) -> Vec<Forecast> {
    let step=FIXED_TICK_SECONDS/f64::from(day.day_length_seconds().max(1.0));
    let start=calendar(day);
    let mut clock=*day;
    let mut entries=Vec::new();
    for call in 1..=calls {
        let at=start+step*call as f64;
        clock.set_day_index(at.floor() as u32);
        clock.set_time_of_day(at.fract() as f32);
        for _ in 0..per_tick.max(1) { entries=forecast(world, &clock, viewer); }
    }
    entries
}
pub fn pending(world:&World)->bool {
    world.orbital.pass_cache.borrow().as_ref().is_none_or(|c|!c.complete())
}
pub fn forecast(world: &World, day: &DayNightCycle, viewer: Vec3) -> Vec<Forecast> {
    let now=calendar(day);
    // A 128 m chart cell is small relative to the orbital shells, but lets a
    // walking operator finish a forecast instead of continually restarting it.
    let observer=(viewer/128.0).floor().as_ivec3();
    let bucket=(now*288.0).floor() as u64;
    let mut slot=world.orbital.pass_cache.borrow_mut();
    let valid=slot.as_ref().is_some_and(|c|c.seed==world.seed && c.observer==observer
        && (!c.complete() || (c.bucket==bucket && c.entries.iter().all(|e|e.closes>now))));
    if !valid {
        *slot=Some(Cache {seed:world.seed,observer,bucket,origin:now,minute:0,entries:Vec::with_capacity(4),
            active:std::array::from_fn(|_|None),done:[false;4]});
    }
    let Some(cache)=slot.as_mut() else {return Vec::new();};
    let kinds=[Kind::Foundry,Kind::TwinHabitat,Kind::MirrorArray,Kind::DeadRelay];
    // Bound both sample count and CPU time. Let an in-progress chart finish even
    // if its refresh bucket changes, so slow frames cannot starve completion.
    // Unit budget: counted evaluations only; the cursor (`cache.minute`) carries over.
    let per_tick=world.rules.systems.enabled(SYSTEM_ID);
    let counted=orbital_pass_unit_budget() || per_tick;
    // World switch: the quota is per clock moment, so extra refreshes in one tick get only the remainder.
    let tick_key=now.to_bits();
    if per_tick && PASS_TICK_KEY.swap(tick_key, Ordering::Relaxed)!=tick_key {
        PASS_TICK_SPENT.store(0, Ordering::Relaxed);
        PASS_TICKS.fetch_add(1, Ordering::Relaxed);
    }
    let was_complete=cache.complete();
    if per_tick && !valid {PASS_CHART_START_TICK.store(PASS_TICKS.load(Ordering::Relaxed), Ordering::Relaxed);}
    let tick_left=if per_tick {PASS_UNITS_PER_CALL.saturating_sub(PASS_TICK_SPENT.load(Ordering::Relaxed) as usize)} else {PASS_UNITS_PER_CALL};
    let units=counted.then_some(engine_core::time::UnitBudget {quota:tick_left});
    let fixed=units.is_some() || DETERMINISTIC_CHART_BUDGET.load(Ordering::Relaxed);
    let started=(!fixed).then(std::time::Instant::now);
    let limit=units.map_or(if fixed {CHART_SAMPLES_PER_STEP} else {32}, |u|u.quota);
    let mut spent=0usize;
    for sample in 0..limit {
        if sample>0 && started.is_some_and(|s|s.elapsed()>=std::time::Duration::from_micros(250)) {break;}
        if units.is_some_and(|u|!u.has_units(spent)) {break;}
        if cache.complete() {break;}
        spent+=1;
        let at=cache.origin+cache.minute as f64/1440.0;
        cache.minute+=1;
        let mut clock=*day;
        clock.set_day_index(at.floor() as u32);
        clock.set_time_of_day(at.fract() as f32);
        let contacts=megastructures::geometric_contacts(world.world_type==crate::world::WorldType::Planet,world.seed,&clock,viewer);
        for (i,kind) in kinds.iter().enumerate() {
            if cache.done[i] {continue;}
            let visible=contacts.iter().find(|c|c.site.kind==*kind && c.elevation_deg>=15.0);
            if let Some(c)=visible {
                let event=cache.active[i].get_or_insert(Forecast {kind:*kind,opens:at,closes:at,peak_degrees:0.0});
                event.closes=at;
                event.peak_degrees=event.peak_degrees.max(c.elevation_deg);
            } else if let Some(mut event)=cache.active[i].take() {
                event.closes=at;cache.entries.push(event);cache.done[i]=true;
            }
        }
    }
    PASSES_EVALUATED.fetch_add(spent as u64, Ordering::Relaxed);
    PASS_REFRESHES.fetch_add(1, Ordering::Relaxed);
    PASS_MAX_PER_CALL.fetch_max(spent as u64, Ordering::Relaxed);
    if per_tick {
        let in_tick=PASS_TICK_SPENT.fetch_add(spent as u64, Ordering::Relaxed)+spent as u64;
        PASS_MAX_PER_TICK.fetch_max(in_tick, Ordering::Relaxed);
        let quota=PASS_UNITS_PER_CALL as u64;
        if spent>0 && in_tick>=quota && in_tick-(spent as u64)<quota {PASS_SATURATED_TICKS.fetch_add(1, Ordering::Relaxed);}
        if !was_complete && cache.complete() {
            let took=PASS_TICKS.load(Ordering::Relaxed).saturating_sub(PASS_CHART_START_TICK.load(Ordering::Relaxed))+1;
            PASS_LAST_CHART_TICKS.store(took, Ordering::Relaxed);
            PASS_CHARTS_DONE.fetch_add(1, Ordering::Relaxed);
        }
    }
    if !cache.complete() {PASSES_DEFERRED.fetch_add(1, Ordering::Relaxed);}
    if cache.complete() {
        for event in &mut cache.active {if let Some(e)=event.take() {cache.entries.push(e);}}
    }
    cache.entries.sort_by(|a,b|a.opens.total_cmp(&b.opens));
    cache.entries.clone()
}
