//! Applies parsed world commands to one player; solo chat and the host share it.
use crate::{
    player::Player,
    world::{DayNightCycle, WeatherPreset, World, adventure, inventory::{Item, ItemStack}},
};
use engine_net::commands::{StatusOp, Weather, WorldChange};

/// The player a command lands on, and what the session lets it change.
pub struct Body<'a> {
    pub player: &'a mut Player,
    /// `/give` needs creative tools.
    pub creative: bool,
}

/// Cumulonimbus share for rain: above the rain bed, below the thunder threshold.
const RAIN_CUMULONIMBUS: f32 = 0.5;

/// Applies `change`; the text is the reply for the player who typed it.
///
/// `body` is `None` for a dedicated host's console. Its `world.inventory`,
/// `world.adventure` and `world.progression.effects` must be the body's own:
/// online, the caller mounts a joiner's and sends the joiner the result.
pub fn apply(change: &WorldChange, world: &mut World, body: Option<Body>, clock: &mut DayNightCycle) -> Result<String, String> {
    match change {
        WorldChange::TeleportTo(at) => {
            let body = body.ok_or("The console has no player")?;
            if world.adventure.is_dead() {
                return Err("Respawn before teleporting".into());
            }
            let scale = world.voxel_scale.meters();
            let here = body.player.pos * scale;
            let metres = glam::Vec3::new(at[0].resolve(here.x), at[1].resolve(here.y), at[2].resolve(here.z));
            let cells = metres / scale;
            let cfg = world.sample_config();
            if !cells.is_finite() || cells.abs().max_element() > 1_000_000.0
                || cells.y < cfg.min_world_y() as f32 || cells.y > cfg.max_world_y() as f32 {
                return Err("Coordinates are outside the world".into());
            }
            place(body.player, cells);
            Ok(format!("Teleported to {:.1} {:.1} {:.1} m", metres.x, metres.y, metres.z))
        }
        WorldChange::Weather(weather) => {
            match weather {
                Weather::Clear => clock.set_weather_preset(WeatherPreset::Clear),
                Weather::Rain => {
                    clock.set_weather_preset(WeatherPreset::Stormy);
                    let mut controls = clock.cloud_controls();
                    controls.cumulonimbus = RAIN_CUMULONIMBUS;
                    clock.set_cloud_controls(controls);
                }
                Weather::Thunder => clock.set_weather_preset(WeatherPreset::Stormy),
            }
            Ok(format!("Weather: {}", capitalised(weather.label())))
        }
        WorldChange::Gamerule { rule, value } => {
            if rule.eq_ignore_ascii_case("irregularfracture") {
                use std::sync::atomic::Ordering::Relaxed;
                let flag = &crate::simulation::rigid::fracture::IRREGULAR;
                if let Some(value) = value {
                    flag.store(*value, Relaxed);
                }
                return Ok(format!("{rule}: {}", flag.load(Relaxed)));
            }
            if rule.eq_ignore_ascii_case("fieldemitters") {
                // Session-only: tending flowers use the shared field evaluator while it is on.
                if let Some(value) = value {
                    world.farming.field_emitters = *value;
                }
                let stats = world.farming.field_stats;
                return Ok(format!("{rule}: {} · Rows: {} · Emitters: {} · Cells: {} · Energy: {} mJ · Pulled: {} · Refused: {}",
                    world.farming.field_emitters, crate::world::field::FIELDS.len(),
                    stats.emitters, stats.cells, stats.spent_mj, world.farming.field_pulled, stats.refused));
            }
            if rule.eq_ignore_ascii_case("waterfronts") {
                use std::sync::atomic::Ordering::Relaxed;
                if let Some(value) = value {
                    crate::simulation::FRONT_LANE.store(*value, Relaxed);
                }
                return Ok(format!("{rule}: {} (served {}, idle {})", crate::simulation::FRONT_LANE.load(Relaxed),
                    crate::simulation::FRONT_SERVED.load(Relaxed), crate::simulation::FRONT_IDLE.load(Relaxed)));
            }
            if rule.eq_ignore_ascii_case("counted_debt") || rule.eq_ignore_ascii_case("countedDebt") {
                // Session-only: cellular carry-over counted in cells, not wall time; off by default, never saved.
                if let Some(value) = value {
                    crate::simulation::set_counted_debt(*value);
                }
                let w = crate::simulation::WorldSimulation::last_work();
                return Ok(format!("{rule}: {} · Carried cells: {} · Steps: {} · Cells: {}",
                    crate::simulation::counted_debt_enabled(), w.debt_cells, w.cellular_steps, w.cells_stepped));
            }
            if rule.eq_ignore_ascii_case("tick_clocked_edits") || rule.eq_ignore_ascii_case("tickClockedEdits") {
                // Session-only: tool edits released by a per-tick count; off by default, never saved.
                if let Some(value) = value {
                    crate::simulation::set_tick_clocked_edits(*value);
                }
                let [queued, released, tick, last] = crate::simulation::tick_clocked_edit_report();
                return Ok(format!("{rule}: {} · Queued: {queued} · Released: {released} · Tick: {tick} · Last step: {last}",
                    crate::simulation::tick_clocked_edits()));
            }
            if rule.eq_ignore_ascii_case("residency_clock") || rule.eq_ignore_ascii_case("residencyClock") {
                // Sets the step_counted_residency rule; reports whether residency runs on fixed
                // steps (rule or the --deterministic-residency-clock startup flag).
                if let Some(value) = value {
                    let mut rules = world.rules;
                    rules.step_counted_residency = *value;
                    world.set_rules(rules);
                }
                return Ok(format!("{rule}: {} · Startup flag: {} · Rule: {} · Tick: {}",
                    crate::simulation::residency::tick_clocked(world),
                    crate::simulation::residency::deterministic_residency_clock(),
                    world.rules.step_counted_residency, world.activity.tick));
            }
            if rule.eq_ignore_ascii_case("planes") {
                // Session-only switch held by the plane manager; off by default and never saved.
                if let Some(value) = value {
                    world.planes.enabled = *value;
                }
                let planes = &world.planes;
                return Ok(format!("{rule}: {} · Rules: {} · Bytes: {} · Fed: {} · Spread: {}", planes.enabled, planes.rule_count(), planes.store.bytes_used(), planes.fed(), planes.spread()));
            }
            if rule.eq_ignore_ascii_case("wand_family_from_table") {
                // Session-only: new wand rolls pick their head family from the seed; off by default, never saved.
                if let Some(value) = value {
                    crate::wand_appearance::set_family_from_table(*value);
                }
                return Ok(format!("{rule}: {}", crate::wand_appearance::family_from_table()));
            }
            if rule.eq_ignore_ascii_case("wand_lineage_line") {
                // Session-only: wand hover card names the family lineage; off by default, never saved.
                if let Some(value) = value {
                    crate::wand_appearance::set_lineage_line(*value);
                }
                return Ok(format!("{rule}: {}", crate::wand_appearance::lineage_line()));
            }
            if rule.eq_ignore_ascii_case("activity_sleep_stamps") {
                // Session-only: stamp idle chunks with the fixed-step tick; off by default, never saved.
                if let Some(value) = value {
                    world.activity.set_sleep_stamps(*value);
                }
                let s = world.activity.sleep;
                return Ok(format!("{rule}: {} · Slept: {} · Woken: {} · Longest gap: {} ticks · Dropped: {}",
                    world.activity.sleep_stamps, s.cells_slept, s.cells_woken, s.wake_gap_ticks_max, s.stamps_evicted));
            }
            if rule.eq_ignore_ascii_case("worker_site_claims") || rule.eq_ignore_ascii_case("workerSiteClaims") {
                // Session-only: settlement workers claim separate fields; off by default, never saved.
                if let Some(value) = value {
                    crate::world::farming::jobs::communities::set_site_claims(*value);
                }
                return Ok(format!("{rule}: {}", crate::world::farming::jobs::communities::site_claims()));
            }
            let target = match rule.to_ascii_lowercase().as_str() {
                "scienceonly" | "science_only" => Some(crate::world::systems::Discipline::ScienceOnly),
                "magiconly" | "magic_only" => Some(crate::world::systems::Discipline::MagicOnly),
                _ => None,
            };
            if let Some(target) = target {
                // Discipline rule (GAME_DESIGN §6.3), stored as the magic and machines switches.
                let mut rules = world.rules;
                let current = rules.systems.discipline();
                let next = match value {
                    Some(true) => target,
                    Some(false) if current == target => crate::world::systems::Discipline::Both,
                    _ => current,
                };
                if next != current {
                    rules.systems.set_discipline(next);
                    world.set_rules(rules);
                    // Switching magic off fizzles the player's wand shots already in
                    // flight, ends a concentration channel and a sustained circle;
                    // hostile and farm shots are not wand casts and stay.
                    if next == crate::world::systems::Discipline::ScienceOnly
                        && world.adventure.end_player_magic()
                    {
                        world.expedition.say("Your spells fade");
                    }
                }
                return Ok(format!("Discipline: {}", world.rules.systems.discipline().id()));
            }
            if rule.eq_ignore_ascii_case("warmiceeditenrol") {
                // Session rule, not saved: edited ice enrols for melting at once.
                if let Some(value) = value {
                    crate::simulation::set_warm_ice_edit_enrol(*value);
                }
                return Ok(format!("{rule}: {}", crate::simulation::warm_ice_edit_enrol()));
            }
            if rule.eq_ignore_ascii_case("meltfrontenrol") {
                // Session rule, not saved: melting ice enrols its ice neighbours.
                if let Some(value) = value {
                    crate::simulation::set_melt_front_enrol(*value);
                }
                return Ok(format!("{rule}: {}", crate::simulation::melt_front_enrol()));
            }
            if rule.eq_ignore_ascii_case("ambienticesweep") {
                // Session rule, not saved: seeded sweep enrols unedited ice in warm air.
                if let Some(value) = value {
                    crate::simulation::set_ambient_ice_sweep(*value);
                }
                return Ok(format!("{rule}: {}", crate::simulation::ambient_ice_sweep()));
            }
            if rule.eq_ignore_ascii_case("shadedicewake") {
                // Session rule, not saved: same as --thermal-shaded-ice-wake; warm
                // buried or shaded ice joins the thermal step without sky exposure.
                if let Some(value) = value {
                    crate::simulation::heat::set_shaded_ice_wake(*value);
                }
                return Ok(format!("{rule}: {}", crate::simulation::heat::shaded_ice_wake_enabled()));
            }
            if rule.eq_ignore_ascii_case("meltwaterconvection") {
                // Session rule, not saved: warm water against ice melts it faster.
                if let Some(value) = value {
                    crate::simulation::heat::set_meltwater_convection(*value);
                }
                return Ok(format!("{rule}: {}", crate::simulation::heat::meltwater_convection_enabled()));
            }
            if rule.eq_ignore_ascii_case("meltwaterscaled") {
                // Session rule, not saved: same as --ice-meltwater-convection; ice
                // with more warm water around it melts faster.
                if let Some(value) = value {
                    crate::simulation::heat::set_meltwater_scaled(Some(*value));
                }
                return Ok(format!("{rule}: {}", crate::simulation::heat::meltwater_scaled_enabled()));
            }
            if rule.eq_ignore_ascii_case("icecondensation") {
                // Session rule, not saved: same as --ice-condensation-melt; air above
                // 0 C warms exposed ice faces each fixed step.
                if let Some(value) = value {
                    crate::simulation::set_ice_condensation_melt(Some(*value));
                }
                return Ok(format!(
                    "{rule}: {} (faces {})",
                    crate::simulation::ice_condensation_melt_enabled(),
                    crate::simulation::ice_condensation_faces()
                ));
            }
            if rule.eq_ignore_ascii_case("warmwatericemelt") {
                // Session rule, not saved: same as --warm-water-ice-melt; warm liquid
                // conducts 4x into the meltable solid it touches.
                if let Some(value) = value {
                    crate::simulation::heat::set_warm_water_ice_melt(*value);
                }
                return Ok(format!("{rule}: {}", crate::simulation::heat::warm_water_ice_melt_enabled()));
            }
            if rule.eq_ignore_ascii_case("ambientairboundary") {
                // Session rule, not saved: same as --thermal-ambient-boundary; open
                // air next to ice stays at the local climate temperature.
                if let Some(value) = value {
                    crate::simulation::heat::set_ambient_boundary(*value);
                }
                return Ok(format!("{rule}: {}", crate::simulation::heat::ambient_boundary_enabled()));
            }
            if rule.eq_ignore_ascii_case("thermalairrelax") {
                // Session rule, not saved: same as --thermal-air-relax; still air
                // next to melting ice moves toward the local climate temperature.
                if let Some(value) = value {
                    crate::simulation::heat::set_air_relax(*value);
                }
                return Ok(format!("{rule}: {}", crate::simulation::heat::air_relax_enabled()));
            }
            if rule.eq_ignore_ascii_case("convectiveairfilm") {
                // Session rule, not saved: warm air against cooler ice exchanges
                // heat faster the larger the temperature difference.
                if let Some(value) = value {
                    crate::simulation::heat::set_convective_air_film(*value);
                }
                return Ok(format!("{rule}: {}", crate::simulation::heat::convective_air_film_enabled()));
            }
            if rule.eq_ignore_ascii_case("wetmeltramp") {
                // Session rule, not saved: same as --thermal-wet-melt-ramp; ice
                // part-way through melting takes heat from warm air faster.
                if let Some(value) = value {
                    crate::simulation::heat::set_thermal_wet_melt_ramp(*value);
                }
                return Ok(format!("{rule}: {}", crate::simulation::heat::thermal_wet_melt_ramp_enabled()));
            }
            if rule.eq_ignore_ascii_case("coldairshedding") {
                // Session rule, not saved: same as --thermal-cold-air-shedding; chilled
                // air beside melting ice drifts back toward the local air temperature.
                if let Some(value) = value {
                    crate::simulation::heat::set_cold_air_shed(*value);
                }
                return Ok(format!("{rule}: {}", crate::simulation::heat::cold_air_shed_enabled()));
            }
            if rule.eq_ignore_ascii_case("weatherairfilm") {
                // Session rule, not saved: wind and rain speed up melting of ice
                // in warm air (same switch as `--thermal-convective-film`).
                if let Some(value) = value {
                    crate::simulation::heat::set_weather_air_film(*value);
                }
                return Ok(format!("{rule}: {}", crate::simulation::heat::weather_air_film_enabled()));
            }
            if rule.eq_ignore_ascii_case("exposedairfilm") {
                // Session rule, not saved: same as --thermal-exposed-film; ice with
                // two or more faces in warm air melts faster on each of them.
                if let Some(value) = value {
                    crate::simulation::heat::set_exposed_film(*value);
                }
                return Ok(format!("{rule}: {}", crate::simulation::heat::exposed_film_enabled()));
            }
            if rule.eq_ignore_ascii_case("freezesurfacewater") {
                // Session rule, not saved: open water under sub-zero air cools and freezes.
                if let Some(value) = value {
                    crate::simulation::heat::set_freeze_surface_water(*value);
                }
                return Ok(format!("{rule}: {}", crate::simulation::heat::freeze_surface_water_enabled()));
            }
            if rule.eq_ignore_ascii_case("warmairmelt") {
                // Session rule, not saved: ice in air above its melt point gets a
                // stronger air film and stays active until it melts.
                if let Some(value) = value {
                    crate::simulation::heat::set_warm_air_melt(*value);
                }
                return Ok(format!("{rule}: {}", crate::simulation::heat::warm_air_melt_enabled()));
            }
            if rule.eq_ignore_ascii_case("keepmeltingiceawake") {
                // Session rule, not saved: ice in air above its melt point stays
                // in the thermal step until it melts (no film boost).
                if let Some(value) = value {
                    crate::simulation::sandbox::set_keep_melting_ice_awake(*value);
                    return Ok(format!("{rule}: {}", crate::simulation::sandbox::keep_melting_ice_awake()));
                }
                return Ok(format!(
                    "{rule}: {} (kept awake {})",
                    crate::simulation::sandbox::keep_melting_ice_awake(),
                    crate::simulation::melting_ice_kept_awake()
                ));
            }
            if rule.eq_ignore_ascii_case("icemultifacemelt") {
                // Session rule, not saved: ice film scales with warm air faces
                // and the ice stays in the thermal step until it melts.
                if let Some(value) = value {
                    crate::simulation::sandbox::set_ice_multiface_melt(*value);
                }
                return Ok(format!("{rule}: {}", crate::simulation::sandbox::ice_multiface_melt()));
            }
            if rule.eq_ignore_ascii_case("icesolarshortwavemelt") {
                // Session rule, not saved: same as --ice-solar-shortwave-melt; direct
                // sun, dimmed by cloud, warms sky-exposed ice in warm air.
                if let Some(value) = value {
                    crate::simulation::sandbox::set_ice_solar_shortwave_melt(*value);
                    return Ok(format!("{rule}: {}", crate::simulation::sandbox::ice_solar_shortwave_melt()));
                }
                let (warmed, melted) = crate::simulation::heat::solar_shortwave_counters();
                return Ok(format!(
                    "{rule}: {} (sun-warmed steps {warmed}, sun melts {melted})",
                    crate::simulation::sandbox::ice_solar_shortwave_melt()
                ));
            }
            if rule.eq_ignore_ascii_case("stormicewake") {
                // Session rule, not saved: storm cover ticks wake surface ice that
                // lost its snow or sits in warm air or torch light.
                if let Some(value) = value {
                    crate::simulation::heat::set_storm_ice_wake(*value);
                }
                return Ok(format!("{rule}: {}", crate::simulation::heat::storm_ice_wake_enabled()));
            }
            if rule.eq_ignore_ascii_case("drainagebudget") {
                // Session rule, not saved: true caps drained water cells per step at the
                // weak-CPU water cap with the round-robin window; false restores unbounded.
                if let Some(value) = value {
                    let cap = if *value { crate::low_spec::WEAK_SIM_CAPS.0 } else { 0 };
                    crate::simulation::set_cellular_drainage_budget(cap);
                    crate::simulation::set_drainage_round_robin(*value);
                }
                return Ok(format!("{rule}: {}", crate::simulation::cellular_drainage_budget() != 0));
            }
            if rule.eq_ignore_ascii_case("drainagestepquota") {
                // Session rule, not saved: true caps drained water cells at a fixed 256 per
                // step in (y, x, z) wake order; false restores the startup flag's off state.
                if let Some(value) = value {
                    crate::simulation::set_drainage_step_quota(*value);
                }
                return Ok(format!("{rule}: {}", crate::simulation::drainage_step_quota_flag()));
            }
            let mut rules = world.rules;
            let flag = match rule.to_ascii_lowercase().as_str() {
                "keepinventory" => &mut rules.keep_inventory,
                "domobspawning" => &mut rules.mob_spawning,
                "dodaylightcycle" => &mut rules.daylight_cycle,
                "pvp" => &mut rules.pvp,
                "kernelpowders" => &mut rules.kernel_powders,
                "waterfollowsallplayers" => &mut rules.water_follows_all_players,
                "stepcountedresidency" => &mut rules.step_counted_residency,
                "looseblocksfall" => &mut rules.loose_blocks_fall,
                "warmicemelts" => &mut rules.warm_ice_melts,
                _ => return Err("Rules: keepInventory, doMobSpawning, doDaylightCycle, pvp, looseBlocksFall, warmIceMelts".into()),
            };
            if let Some(value) = value {
                *flag = *value;
            }
            let text = format!("{rule}: {flag}");
            if value.is_some() {
                world.set_rules(rules);
            }
            Ok(text)
        }
        WorldChange::Give { item, count } => {
            if !body.ok_or("The console has no player")?.creative {
                return Err("Use /gamemode creative before /give".into());
            }
            let item = resolve_item(item).ok_or("Unknown item")?;
            let given = give(world, item, *count);
            match count - given {
                0 => Ok(format!("Given: {} × {given}", item.name())),
                left => Ok(format!("Given: {} × {given} · Pack full: {left} not given", item.name())),
            }
        }
        WorldChange::City(op) => {
            use engine_net::commands::CityOp;
            let body = body.ok_or("The console has no player")?;
            let feet = body.player.pos * world.voxel_scale.meters();
            let op = match op {
                CityOp::Report => crate::world::city_trade::Op::Report,
                CityOp::Sell { item, count } => crate::world::city_trade::Op::Sell { item, count: *count },
                CityOp::Buy(count) => crate::world::city_trade::Op::Buy { count: *count },
            };
            crate::world::city_trade::apply(world, feet, op, resolve_item)
        }
        WorldChange::Summon(name) => {
            let body = body.ok_or("The console has no player")?;
            if world.adventure.is_dead() {
                return Err("Respawn before summoning".into());
            }
            let scale = world.voxel_scale.meters();
            let ahead = body.player.forward_dir() * glam::Vec3::new(1.0, 0.0, 1.0);
            // Assemble command: the connected blocks one cell ahead of the feet become one body.
            if name.eq_ignore_ascii_case("contraption") {
                if !(world.rules.systems.enabled("automation") && world.rules.systems.enabled("contraptions")) {
                    return Err("Contraptions are off in this world".into());
                }
                let seed = (body.player.pos + ahead.normalize_or_zero()).floor().as_ivec3().to_array();
                let mut bodies = std::mem::take(&mut world.bodies);
                let made = bodies.assemble("contraption", seed, |p| world.solid(glam::IVec3::from_array(p)));
                world.bodies = bodies;
                let (_, cells) = made?;
                return Ok(format!("Assembled: {cells} blocks"));
            }
            // Drive commands: every assembled body heads along its guide, or stops.
            let go = name.eq_ignore_ascii_case("contraption go");
            if go || name.eq_ignore_ascii_case("contraption stop") {
                if !(world.rules.systems.enabled("automation") && world.rules.systems.enabled("contraptions")) {
                    return Err("Contraptions are off in this world".into());
                }
                let count = world.bodies.drive(go.then_some(crate::world::body::LEGACY_DEST));
                return Ok(if go { format!("Contraptions moving: {count}") } else { format!("Contraptions stopped: {count}") });
            }
            // The same two commands with a body number set only that body.
            let lower = name.to_ascii_lowercase();
            let one = lower.strip_prefix("contraption go ").map(|n| (true, n))
                .or_else(|| lower.strip_prefix("contraption stop ").map(|n| (false, n)));
            if let Some((go, number)) = one {
                if !(world.rules.systems.enabled("automation") && world.rules.systems.enabled("contraptions")) {
                    return Err("Contraptions are off in this world".into());
                }
                let mut words = number.split_whitespace();
                let id: u32 = words.next().and_then(|w| w.parse().ok()).ok_or("Give a contraption number")?;
                // A block count after the number sends that body a set distance.
                if let (true, Some(word)) = (go, words.next()) {
                    let blocks: i32 = word.parse().map_err(|_| "Give a whole number of blocks")?;
                    world.bodies.drive_by(id, blocks).ok_or("No contraption has that number")?;
                    return Ok(format!("Contraption moving: {id}, {blocks} blocks"));
                }
                if !world.bodies.drive_one(id, go.then_some(crate::world::body::LEGACY_DEST)) {
                    return Err("No contraption has that number".into());
                }
                return Ok(if go { format!("Contraption moving: {id}") } else { format!("Contraption stopped: {id}") });
            }
            // List the body numbers the go, stop and remove commands take.
            if lower == "contraption list" {
                if !(world.rules.systems.enabled("automation") && world.rules.systems.enabled("contraptions")) {
                    return Err("Contraptions are off in this world".into());
                }
                return Ok(world.bodies.list_text(8));
            }
            // Show one body: state, block count, place, distance moved and joints.
            if let Some(number) = lower.strip_prefix("contraption show ") {
                if !(world.rules.systems.enabled("automation") && world.rules.systems.enabled("contraptions")) {
                    return Err("Contraptions are off in this world".into());
                }
                let id: u32 = number.trim().parse().map_err(|_| "Give a contraption number")?;
                return Ok(world.bodies.show_text(id).ok_or("No contraption has that number")?);
            }
            // Joint: the body's first block comes loose after the body has moved that many blocks.
            if let Some(rest) = lower.strip_prefix("contraption joint ") {
                if !(world.rules.systems.enabled("automation") && world.rules.systems.enabled("contraptions")) {
                    return Err("Contraptions are off in this world".into());
                }
                let mut words = rest.split_whitespace();
                let id: u32 = words.next().and_then(|w| w.parse().ok()).ok_or("Give a contraption number")?;
                let blocks: i32 = words.next().and_then(|w| w.parse().ok()).filter(|b| *b >= 0).ok_or("Give a whole number of blocks")?;
                world.bodies.add_joint(id, blocks)?;
                return Ok(format!("Contraption joint set: {id}, {blocks} blocks"));
            }
            // Check one body against the world: blocks that are gone leave it, loose parts split off.
            // Without a number the check runs over every body.
            if lower == "contraption check" {
                if !(world.rules.systems.enabled("automation") && world.rules.systems.enabled("contraptions")) {
                    return Err("Contraptions are off in this world".into());
                }
                let mut bodies = std::mem::take(&mut world.bodies);
                let (count, lost, parts) = bodies.prune_all(|p| world.solid(glam::IVec3::from_array(p)));
                world.bodies = bodies;
                return Ok(format!("Contraptions checked: {count}, {lost} blocks lost, {parts} split off"));
            }
            if let Some(number) = lower.strip_prefix("contraption check ") {
                if !(world.rules.systems.enabled("automation") && world.rules.systems.enabled("contraptions")) {
                    return Err("Contraptions are off in this world".into());
                }
                let id: u32 = number.trim().parse().map_err(|_| "Give a contraption number")?;
                let mut bodies = std::mem::take(&mut world.bodies);
                let checked = bodies.prune(id, |p| world.solid(glam::IVec3::from_array(p)));
                world.bodies = bodies;
                let (lost, parts) = checked.ok_or("No contraption has that number")?;
                return Ok(format!("Contraption checked: {id}, {lost} blocks lost, {parts} split off"));
            }
            // Take one body apart: its record goes, the blocks stay in the world.
            if let Some(number) = lower.strip_prefix("contraption remove ") {
                if !(world.rules.systems.enabled("automation") && world.rules.systems.enabled("contraptions")) {
                    return Err("Contraptions are off in this world".into());
                }
                let id: u32 = number.trim().parse().map_err(|_| "Give a contraption number")?;
                let cells = world.bodies.remove(id).ok_or("No contraption has that number")?;
                return Ok(format!("Contraption removed: {id}, {cells} blocks"));
            }
            let (kind, label) = adventure::species_named(name).ok_or("Unknown creature")?;
            let feet = body.player.pos * scale + ahead.normalize_or_zero() * 3.0;
            adventure::summon(world, kind, feet)?;
            Ok(format!("Summoned: {label}"))
        }
        WorldChange::WorldBorder(metres) => {
            // Session-only, so the rules sidecar is left as it is.
            world.rules.border_m = *metres;
            Ok(if *metres == 0 { "World Border: Off".to_owned() } else { format!("World Border: {metres} m") })
        }
        WorldChange::Status(op) => {
            use crate::world::progression::effects::{Kind, MAX_LEVEL, MAX_SECONDS};
            body.ok_or("The console has no player")?;
            match op {
                StatusOp::Clear => {
                    world.progression.effects.clear();
                    Ok("Effects: Cleared".into())
                }
                StatusOp::Give { name, seconds, level } => {
                    let kind = Kind::parse(name)
                        .ok_or("Effects: regeneration, speed, slowness, strength, weakness, poison, fire_resistance")?;
                    if *seconds > MAX_SECONDS {
                        return Err(format!("Seconds: 1–{MAX_SECONDS:.0}"));
                    }
                    if *level > MAX_LEVEL {
                        return Err(format!("Level: 1–{MAX_LEVEL}"));
                    }
                    world.progression.effects.add(kind, *seconds, *level);
                    Ok(format!("Effect: {} {level} · {seconds:.0}s", kind.name()))
                }
            }
        }
    }
}

/// Moves a body to `cells` at rest, without the fall it was in.
pub fn place(player: &mut Player, cells: glam::Vec3) {
    player.pos = cells;
    player.precise_pos = cells.as_dvec3();
    player.vel = glam::Vec3::ZERO;
    player.movement.fall_speed = 0.0;
    player.air_seconds = 0.0;
    let _ = player.take_pending_harm();
}

/// Inserts up to `count` of `item` into the mounted pack, one stack at a time.
fn give(world: &mut World, item: Item, count: u32) -> u32 {
    let limit = world.inventory.stack_limit(item).max(1);
    let mut given = 0;
    while given < count {
        let (inserted, remaining) = world.inventory.try_insert_pack_first(ItemStack::new(item, (count - given).min(limit)));
        given += inserted;
        if remaining > 0 || inserted == 0 {
            break;
        }
    }
    world.item_ledger.enable_from_env();
    if given > 0 {
        let (step, key) = (world.adventure.step_tick, crate::world::item_ledger::item_key(&item));
        world.item_ledger.record(step, 0, key, given as i32, crate::world::item_ledger::Reason::CreativeGrant);
    }
    world.sync_from_inventory();
    if let Item::Weapon(tier) = item
        && given > 0
    {
        let _ = world.adventure.select_weapon(tier as u32);
    }
    given
}

fn capitalised(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// Catalogue item or placeable block named `name`, ignoring case, spaces and underscores.
pub fn resolve_item(name: &str) -> Option<Item> {
    let key = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    let wanted = key(name.trim_start_matches("minecraft:"));
    if let Some(item) = crate::egui_ui::creative_items().iter().copied().find(|i| key(i.name()) == wanted) {
        return Some(item);
    }
    engine_content::ALL_BLOCK_IDS
        .iter()
        .copied()
        .find(|b| key(&format!("{b:?}")) == wanted || key(b.display_name()) == wanted)
        .and_then(Item::canonical_block)
        .map(Item::Block)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::WorldType;
    use engine_net::commands::Coord;

    fn body(player: &mut Player) -> Option<Body<'_>> {
        Some(Body { player, creative: true })
    }

    #[test]
    fn teleport_resolves_relative_axes_and_rejects_the_void() {
        let mut world = World::new(WorldType::Superflat, engine_core::VoxelScalePreset::HalfMeter);
        let mut player = Player::new();
        player.pos = world.suggested_spawn();
        player.vel = glam::Vec3::ONE;
        let mut clock = DayNightCycle::default();
        let start_m = player.pos * world.voxel_scale.meters();
        let up = WorldChange::TeleportTo([
            Coord { relative: true, value: 0.0 },
            Coord { relative: true, value: 4.0 },
            Coord { relative: false, value: -12.0 },
        ]);
        apply(&up, &mut world, body(&mut player), &mut clock).unwrap();
        let now_m = player.pos * world.voxel_scale.meters();
        assert!((now_m - glam::Vec3::new(start_m.x, start_m.y + 4.0, -12.0)).abs().max_element() < 1e-3, "metres, not cells");
        assert_eq!(player.vel, glam::Vec3::ZERO);
        let void = WorldChange::TeleportTo([Coord { relative: false, value: 0.0 }, Coord { relative: false, value: -100_000.0 }, Coord { relative: false, value: 0.0 }]);
        assert!(apply(&void, &mut world, body(&mut player), &mut clock).is_err());
    }

    #[test]
    fn bodies_take_effects_and_the_console_sets_the_border() {
        let mut world = World::new(WorldType::Superflat, engine_core::VoxelScalePreset::OneMeter);
        let mut player = Player::new();
        let mut clock = DayNightCycle::default();
        assert!(apply(&WorldChange::WorldBorder(200), &mut world, None, &mut clock).is_ok());
        assert_eq!(world.rules.border_m, 200);
        let speed = WorldChange::Status(StatusOp::Give { name: "speed".into(), seconds: 30.0, level: 1 });
        assert!(apply(&speed, &mut world, body(&mut player), &mut clock).is_ok());
        assert_eq!(world.progression.effects.level(crate::world::progression::effects::Kind::Speed), 1);
        let long = WorldChange::Status(StatusOp::Give { name: "speed".into(), seconds: 99_999.0, level: 1 });
        assert!(apply(&long, &mut world, body(&mut player), &mut clock).is_err());
        assert_eq!(apply(&speed, &mut world, None, &mut clock), Err("The console has no player".into()));
        assert!(apply(&WorldChange::Weather(engine_net::commands::Weather::Rain), &mut world, None, &mut clock).is_ok(), "the console sets weather");
    }
}
