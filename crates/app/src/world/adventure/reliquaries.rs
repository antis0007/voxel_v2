//! Diegetic, deterministic discovery objects. Record flags survive saves and streaming.
use super::*;

mod access;
mod discovery;
pub(super) use discovery::Discovery;

// These values belong to the existing save format; do not renumber them.
const BOSS_DEFEATED: u32 = 1 << 3;
const GUARDIANS_CLEARED: u32 = 1 << 8;
pub(super) const AWAKENED: u32 = 1 << 9;
pub(super) const CLAIMED: u32 = 1 << 10;
pub(super) const PHYSICAL: u32 = 1 << 11;

const RELIC_REACH: f32 = 3.8;
const RELIC_AIM_RADIUS: f32 = 0.75;
const RELIC_FOCUS_HEIGHT: f32 = 0.85;
const BOSS_VIEW_RANGE: f32 = 32.0;
const ENEMY_FOCUS_RANGE: f32 = 26.0;
const ENEMY_MIN_ALIGNMENT: f32 = 0.94;

#[derive(Clone)]
#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
pub struct Reliquary {
    pub site: IVec3,
    pub pos: Vec3,
    pub kind: u32,
    pub state: u32,
}

/// One prompt shape is shared with world mechanisms so the HUD has one path.
pub type RelicFocus = crate::world::interaction::Prompt;

#[derive(Clone)]
#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
pub struct BossView {
    #[cfg_attr(feature="multiplayer", serde(deserialize_with="crate::multiplayer::text::string"))]

    pub name: crate::world::interaction::Text,
#[cfg_attr(feature="multiplayer", serde(deserialize_with="crate::multiplayer::text::optional"))]
    pub action: Option<crate::world::interaction::Text>,
    pub health: f32,
    pub maximum: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RelicStage {
    Sealed,
    Dormant,
    Awakened,
    Ready,
    Claimed,
}

fn relic_stage(kind: u32, state: u32) -> RelicStage {
    if state & CLAIMED != 0 {
        RelicStage::Claimed
    } else if state & GUARDIANS_CLEARED == 0 {
        RelicStage::Sealed
    } else if bosses::kind(kind) > 0 && state & BOSS_DEFEATED == 0 {
        if state & AWAKENED == 0 {
            RelicStage::Dormant
        } else {
            RelicStage::Awakened
        }
    } else {
        RelicStage::Ready
    }
}

fn stage_for(relic: &Reliquary, state: u32) -> RelicStage {
    // This site has no ambient guard prerequisite. Do not persist fictitious
    // guard kills or award site-clear credit before its actual guardian falls.
    relic_stage(relic.kind, state | if observatory::is_site(relic.site) {
        GUARDIANS_CLEARED
    } else { 0 })
}

fn workshop_relic(relic: &Reliquary) -> bool {
    relic.site == IVec3::ZERO && relic.kind == 0
}

fn finite_position(p: Vec3) -> bool {
    p.x.is_finite() && p.y.is_finite() && p.z.is_finite()
}

fn unit_direction(direction: Vec3) -> Option<Vec3> {
    let length_squared = direction.length_squared();
    if length_squared.is_finite() && length_squared > 0.0 {
        Some(direction / length_squared.sqrt())
    } else {
        None
    }
}

fn find_placement(center: Vec3, mut supported: impl FnMut(Vec3) -> bool) -> Option<Vec3> {
    if !finite_position(center) {
        return None;
    }
    for i in 0..20 {
        // All four initial indices have radius zero. Probe that column only once,
        // preserving the order and coordinates of every distinct candidate.
        if (1..4).contains(&i) {
            continue;
        }
        let a = i as f32 * 2.4;
        let r = (i / 4) as f32 * 1.5;
        let xz = center + Vec3::new(a.cos() * r, 0.0, a.sin() * r);
        for j in 0..24 {
            let p = xz + Vec3::Y * (3.0 - j as f32 * 0.25);
            if supported(p) {
                return Some(p);
            }
        }
    }
    None
}

fn stand_up(world: &World, at: Vec3) -> Vec3 {
    // World Y is up only at the bottom of the tube. Around the shell that
    // offset sinks into the crust and a farther relic takes the prompt.
    let shell = world.world_type == crate::world::WorldType::Manyfold
        && engine_worldgen::manyfold::shell_curve(world.generator_version).is_some();
    if !shell {
        return Vec3::Y;
    }
    (-engine_worldgen::manyfold::acceleration_for(world.generator_version, at))
        .try_normalize()
        .unwrap_or(Vec3::Y)
}

/// Status line shown when the reliquary reward `kind` is area-gated, naming the
/// first missing gate boss; `None` when the area is open or gating is off.
pub(crate) fn area_gate_refusal(kind: u32, defeated_kinds: &[u32], rule_on: bool) -> Option<String> {
    let gate = boss_states::area_gate_blocker(kind, defeated_kinds, rule_on)?;
    if gate == boss_states::UNNAMED_GATE {
        return Some("The guardian stays dormant. Defeat more guardians first.".into());
    }
    let need = bosses::name(bosses::kind(gate));
    Some(format!("The guardian stays dormant. Defeat {need} first."))
}

/// Focus prompt for a dormant reliquary: area-gated ones reuse the sealed
/// prompt so the player is not offered an awaken that will be refused.
pub(crate) fn dormant_action(gated: bool) -> &'static str {
    // A state, not a count: only a cleared flag exists, so "Remaining" promised a number it never had.
    if gated { "Sealed" } else { "[F] Awaken Guardian" }
}

impl Adventure {
    /// What-if gate check for the `boss_state` op: refusal line per gated kind
    /// given `defeated_kinds` instead of the world's records. Read-only.
    pub fn area_gate_what_if(&self, world: &World, defeated_kinds: &[u32]) -> serde_json::Value {
        let rule_on = world.rules.systems.enabled("boss_area_gate");
        let table = boss_states::boss_gate_table();
        let mut out = serde_json::Map::new();
        for a in &table.areas {
            let line = area_gate_refusal(a.kind, defeated_kinds, rule_on);
            let opens = boss_states::areas_opened_by(a.kind, defeated_kinds, rule_on);
            out.insert(a.kind.to_string(), serde_json::json!({"open": line.is_none(), "prompt": dormant_action(line.is_some()), "line": line, "opens": opens}));
        }
        // A kind with no area row is never gated.
        out.insert("ungated".into(), serde_json::json!({"open": area_gate_refusal(u32::MAX, defeated_kinds, rule_on).is_none()}));
        serde_json::Value::Object(out)
    }

    /// True when the `boss_token_gate` rule is on and reward `kind`'s arena
    /// still needs more victory tokens (assets/boss_token_gates.ron).
    fn token_gate_closed(&self, world: &World, kind: u32) -> bool {
        if !world.rules.systems.enabled("boss_token_gate") || bosses::kind(kind) != 8 {
            return false;
        }
        let tokens = self.records.values().filter(|s| **s & BOSS_DEFEATED != 0).count() as u32;
        !bosses::gate_open("queen_arena", tokens)
    }

    /// Reward kinds of reliquaries whose guardians are defeated.
    fn defeated_reward_kinds(&self, world: &World) -> Vec<u32> {
        let cfg = world.sample_config();
        self.records
            .iter()
            .filter(|(_, s)| **s & BOSS_DEFEATED != 0)
            .map(|(site, _)| sites::reward_kind(&cfg, *site))
            .collect()
    }

    /// Area gate state for the `boss_state` engine op: whether gating applies
    /// and, per gated reward kind, the missing gate boss kind (null = open).
    pub fn area_gate_json(&self, world: &World) -> serde_json::Value {
        let rule_on = world.rules.systems.enabled("boss_area_gate");
        let table = boss_states::boss_gate_table();
        let defeated = self.defeated_reward_kinds(world);
        let areas: Vec<serde_json::Value> = table
            .areas
            .iter()
            .map(|a| {
                let blocker = boss_states::area_gate_blocker(a.kind, &defeated, rule_on);
                serde_json::json!({"kind": a.kind, "area": a.area, "open": blocker.is_none(), "blocker": blocker})
            })
            .collect();
        serde_json::json!({"active": table.enforce || rule_on, "defeated": defeated, "areas": areas, "token_gated": self.token_gate_closed(world, 8)})
    }

    /// Read-only record dump for the `reliquary_probe` op (max 32 rows).
    pub fn reliquary_probe_json(&self, world: &World, site: Option<[i32; 3]>) -> serde_json::Value {
        let want = site.map(|s| IVec3::new(s[0], s[1], s[2]));
        let cfg = world.sample_config();
        let rows: Vec<_> = self.records.iter().filter(|(s, _)| want.map_or(true, |w| **s == w)).collect();
        let shown: Vec<serde_json::Value> = rows.iter().take(32).map(|(s, st)| serde_json::json!({
            "site": [s.x, s.y, s.z], "kind": sites::reward_kind(&cfg, **s), "state": **st,
            "boss_defeated": **st & BOSS_DEFEATED != 0, "guardians_cleared": **st & GUARDIANS_CLEARED != 0,
            "awakened": **st & AWAKENED != 0, "claimed": **st & CLAIMED != 0})).collect();
        let defeated = rows.iter().filter(|(_, st)| **st & BOSS_DEFEATED != 0).count();
        let research_met = world.factory.chips.production.demonstrated(0, 1);
        let boss_rows = crate::world::factory::chips::sequence::sequences().iter()
            .find(|s| s.id == "boss_encounter").map_or(0, |s| s.steps.len());
        serde_json::json!({"count": rows.len(), "shown": shown.len(), "records": shown,
            "research_met": research_met, "boss_encounter_rows": boss_rows,
            "guardians_cleared": rows.iter().filter(|(_, st)| **st & GUARDIANS_CLEARED != 0).count(),
            "claimed": rows.iter().filter(|(_, st)| **st & CLAIMED != 0).count(),
            "awakened": rows.iter().filter(|(_, st)| **st & AWAKENED != 0).count(),
            "total_records": self.records.len(),
            "truncated": rows.len() > shown.len(),
            "boss_encounter_present": boss_rows > 0,
            "boss_defeated": defeated, "area_gates": self.area_gate_json(world)})
    }

    fn valid_relic_kind(&self, kind: u32) -> bool {
        // Use the actual field width; the parent owns the discovery mask's type.
        let discovery_bits = (std::mem::size_of_val(&self.discoveries) * 8) as u32;
        kind < discovery_bits && (kind as usize) < inscriptions::INSCRIPTIONS.len()
    }

    // Persisted records are authoritative; streamed objects retain a snapshot.
    fn relic_state(&self, relic: &Reliquary) -> u32 {
        self.records
            .get(&relic.site)
            .copied()
            .unwrap_or(relic.state)
    }

    // Call only after checking record capacity and completing fallible prerequisites.
    fn add_relic_flags(&mut self, index: usize, flags: u32) {
        let site = self.reliquaries[index].site;
        let snapshot = self.reliquaries[index].state;
        let record = self.records.entry(site).or_insert(snapshot);
        *record |= flags;
        let state = *record;
        self.reliquaries[index].state = state;
    }

    pub(super) fn publish_reliquaries(&mut self, world: &World, feet: Vec3) {
        let mut trace = crate::gameplay_trace::Trace::new();
        let cfg = world.sample_config();
        if self.relic_discovery.invalidate(cfg, feet) {
            self.reliquaries.clear();
            self.stations.clear();
            self.relic_focus = None;
        }
        let Some(result) = self.relic_discovery.take(cfg, feet) else { return; };
        if !std::sync::Arc::ptr_eq(&result.snapshot.regions.root, &world.regions.view.root) {
            return;
        }
        // Keep the independently admitted Observatory until its next live refresh.
        self.reliquaries.retain(|relic| observatory::is_site(relic.site));
        let nearby: Vec<IVec3> = result.candidates.iter().map(|candidate| candidate.site).collect();
        for discovery::Candidate { site, placement, kind } in result.candidates {
            if !self.valid_relic_kind(kind) {
                continue;
            }
            let Some(pos) = placement.and_then(|plan| plan.current(world, &result.snapshot)) else {
                continue;
            };
            if !self.admit_record(site, &nearby) {
                continue;
            }
            // A failed placement must not consume a new persistent record slot.
            // Existing records keep their saved flags; only a new slot starts as PHYSICAL.
            let state = *self.records.entry(site).or_insert(PHYSICAL);
            self.reliquaries.push(Reliquary {
                site,
                pos,
                kind,
                state,
            });
        }
        trace.mark("reliquary-placement");
    }

    pub(super) fn update_reliquaries(&mut self, world: &mut World, feet: Vec3) {
        let mut trace = crate::gameplay_trace::Trace::new();
        self.relic_discovery.request(world, feet);
        trace.mark("reliquary-site-request");
        self.reliquaries.retain(|relic| !observatory::is_site(relic.site));
        observatory::append(self, world, feet);
        access::tend(self, world);
        self.update_stations(world);
        trace.mark("reliquary-maintenance");
    }

    pub(crate) fn focused_relic_distance(&self, world: &World, eye: Vec3, forward: Vec3) -> Option<f32> {
        let index = self.focused_relic(world, eye, forward)?;
        Some(self.reliquaries.get(index)?.pos.distance(eye))
    }

    pub(crate) fn interaction_prompt(&self) -> Option<RelicFocus> { self.relic_focus }

    pub(crate) fn focused_relic(&self, world: &World, eye: Vec3, forward: Vec3) -> Option<usize> {
        if !finite_position(eye) {
            return None;
        }
        let forward = unit_direction(forward)?;
        let mut closest = None;
        let mut closest_distance_squared = RELIC_REACH * RELIC_REACH;
        for (i, relic) in self.reliquaries.iter().enumerate() {
            if !self.valid_relic_kind(relic.kind) {
                continue;
            }
            let target = relic.pos + stand_up(world, relic.pos) * RELIC_FOCUS_HEIGHT;
            let offset = target - eye;
            let distance_squared = offset.length_squared();
            let along = offset.dot(forward);
            if !(distance_squared < closest_distance_squared && along > 0.0) {
                continue;
            }
            if (offset - forward * along).length_squared() >= RELIC_AIM_RADIUS * RELIC_AIM_RADIUS {
                continue;
            }
            // Occluded candidates never hide a farther visible candidate.
            if line(world, eye, target) {
                closest = Some(i);
                closest_distance_squared = distance_squared;
            }
        }
        closest
    }

    pub(super) fn refresh_focus(&mut self, world: &World, eye: Vec3, forward: Vec3) {
        if !finite_position(eye) {
            self.relic_focus = None;
            self.undercrown_focus = None;
            self.boss_view = None;
            self.enemy_focus = None;
            return;
        }
        let direction = unit_direction(forward);
        self.relic_focus = direction
            .and_then(|forward| self.focused_relic(world, eye, forward))
            .map(|i| {
                let relic = &self.reliquaries[i];
                let state = self.relic_state(relic);
                let rescue = self.companion.is_none() && workshop_relic(relic)
                    && crate::world::workshop::has_lanterncap(&world.sample_config());
                if relic.site == IVec3::ZERO && state & CLAIMED != 0 && !rescue {
                    return self.heart_focus();
                }
                let boss = bosses::kind(relic.kind);
                RelicFocus {
                    title: if rescue {
                        "Trapped Lanterncap"
                    } else if boss > 0 {
                        bosses::name(boss)
                    } else {
                        inscriptions::INSCRIPTIONS[relic.kind as usize].name
                    },
                    action: match stage_for(relic, state) {
                        RelicStage::Ready | RelicStage::Claimed if rescue => "[F] Free Lanterncap",
                        RelicStage::Claimed => "[F] Attune · Next Relic",
                        RelicStage::Sealed => "Sealed",
                        RelicStage::Dormant => {
                            let rule_on = world.rules.systems.enabled("boss_area_gate");
                            let gated = boss_states::area_gate_blocker(relic.kind, &self.defeated_reward_kinds(world), rule_on).is_some()
                                || self.token_gate_closed(world, relic.kind);
                            dormant_action(gated)
                        }
                        RelicStage::Awakened => "Guardian Active",
                        RelicStage::Ready if relic.kind == 8 => "[F] Claim Levitation",
                        RelicStage::Ready => "[F] Claim Relic",
                    },
                }
            });
        if let Some(forward) = direction
            && let Some(focus) = self.station_focus(world, eye, forward) {
                self.relic_focus = Some(focus);
            }
        if let Some(ray) = direction
            && let Some(prompt) = self.enemies.iter().find_map(|e| engine::focus(e, world, eye, ray)) {
            self.relic_focus = Some(prompt);
        }

        let mut closest_boss = None;
        let mut closest_boss_distance_squared = BOSS_VIEW_RANGE * BOSS_VIEW_RANGE;
        let mut focused_enemy = None;
        let mut best_enemy_score = f32::INFINITY;
        for enemy in &self.enemies {
            // NaN health counts as dead; keep the negated form on purpose.
            #[allow(clippy::neg_cmp_op_on_partial_ord)]
            if !(enemy.health > 0.0) {
                continue;
            }
            let center = enemy.center();
            let offset = center - eye;
            let distance_squared = offset.length_squared();
            if is_boss(enemy.kind) && distance_squared < closest_boss_distance_squared {
                closest_boss = Some(enemy);
                closest_boss_distance_squared = distance_squared;
            }
            let Some(forward) = direction else {
                continue;
            };
            // A disguise must not announce its species and health across the room.
            // Its physical seam/glint and player attacks remain valid counterplay.
            if enemy.encounter.concealed
                || super::field_foes::tree_dormant(enemy)
                || (super::aberrations::tree_roper(enemy.kind) && !super::aberrations::tree_roused(enemy))
            {
                continue;
            }
            if !(distance_squared > 0.1 * 0.1
                && distance_squared <= ENEMY_FOCUS_RANGE * ENEMY_FOCUS_RANGE)
            {
                continue;
            }
            let distance = distance_squared.sqrt();
            let alignment = (forward.dot(offset) / distance).clamp(-1.0, 1.0);
            if alignment <= ENEMY_MIN_ALIGNMENT {
                continue;
            }
            let score = distance * (1.05 - alignment);
            if score < best_enemy_score && line(world, eye, center) {
                focused_enemy = Some(enemy);
                best_enemy_score = score;
            }
        }
        self.boss_view = closest_boss.map(|enemy| BossView {
            action: if enemy.kind == engine::KIND {
                engine::action_name(enemy)
            } else if enemy.kind == glassweaver::KIND {
                glassweaver::action_name(enemy)
            } else if enemy.kind==matron::KIND {matron::action_name(enemy)}
            else if enemy.kind == thunderhen::KIND { thunderhen::action_name(enemy) } else {None},
            name: bosses::title(enemy),
            health: enemy.health,
            maximum: enemy.max_health(),
        });
        self.enemy_focus = focused_enemy.map(|enemy| super::EnemyFocus {
            kind: enemy.kind,
            name: super::encounters::name(enemy),
            health: enemy.health,
            maximum: enemy.max_health(),
            frozen: enemy.slow > 0.0,
            affixes: enemy.affixes,
            status: enemy.status,
            shield: enemy.shield,
            combat_cue: if vault_fight::lead(enemy) {
                if enemy.tell > 0.0 || enemy.charge > 0.0 { Some(CombatCue::Rush) }
                else if enemy.encounter.exposed > 0.0 { Some(CombatCue::Exposed) }
                else { None }
            } else { None },
        });
        // Reliquaries keep priority; mechanisms only advertise themselves when
        // no relic or station is already focused.
        self.undercrown_focus = if self.relic_focus.is_some() {
            None
        } else {
            direction.and_then(|forward| crate::manyfold::undercroft::focus(world, eye, forward)
                .or_else(|| crate::manyfold::weave::focus(world, eye, forward))
                .or_else(|| undercrown::focus(world, eye, forward)))
        };
    }

    pub(super) fn interact_relic(&mut self, world: &mut World, feet: Vec3, eye: Vec3, forward: Vec3) -> bool {
        if !finite_position(eye) {
            return false;
        }
        let Some(forward) = unit_direction(forward) else {
            return false;
        };
        if let Some(i) = self.enemies.iter().position(|e| engine::focus(e, world, eye, forward).is_some()) {
            engine::secure(&mut self.enemies[i], world);
            return true;
        }
        if self.interact_station(world, eye, forward) {
            return true;
        }
        let Some(i) = self.focused_relic(world, eye, forward) else {
            return false;
        };
        let relic = self.reliquaries[i].clone();
        let state = self.relic_state(&relic);
        let stage = stage_for(&relic, state);
        let rescue = self.companion.is_none() && workshop_relic(&relic)
            && crate::world::workshop::has_lanterncap(&world.sample_config())
            && matches!(stage, RelicStage::Ready | RelicStage::Claimed);
        let rescued = rescue && growth::lanterncap::rescue(self, world, feet);
        if rescued {
            world.expedition.say("Lanterncap freed · Follows and lights your way");
        } else if rescue {
            world.expedition.say("Lanterncap · Needs room beside you");
        }
        if rescue && stage == RelicStage::Claimed {
            if rescued { sound(&mut self.sounds, Cue::Treasure, Some(relic.pos), 0.75); }
            return true;
        }
        match stage {
            RelicStage::Claimed => {
                if self.puzzle_cd > 0.0 { return true; }
                self.puzzle_cd = 1.0;
                self.respawn_point = Some(relic.pos + stand_up(world, relic.pos) * 0.45);
                self.health = (self.health + 18.0).min(self.max_health());
                self.mana = (self.mana + 25.0).min(self.max_mana());
                sound(&mut self.sounds, Cue::Mend, Some(relic.pos), 0.65);
                self.pickup_burst(relic.pos + stand_up(world, relic.pos) * 0.6, [0.45, 0.95, 0.55]);
                if relic.site == IVec3::ZERO {
                    self.use_heart(world, relic.pos);
                } else {
                    self.chart_route(world, relic.pos);
                }
                return true;
            }
            RelicStage::Sealed | RelicStage::Awakened => return true,
            RelicStage::Dormant | RelicStage::Ready => {}
        }
        if self.records.len() >= MAX_RECORDS && !self.records.contains_key(&relic.site) {
            world
                .expedition
                .say("The expedition cannot record another relic yet.");
            return true;
        }
        if stage == RelicStage::Dormant {
            // Area gates (assets/boss_gates.ron); inert unless `enforce` or
            // the `boss_area_gate` world system is on.
            let area_rule = world.rules.systems.enabled("boss_area_gate");
            let defeated = self.defeated_reward_kinds(world);
            if let Some(line) = area_gate_refusal(relic.kind, &defeated, area_rule) {
                world.expedition.say(line);
                return true;
            }
            if self.token_gate_closed(world, relic.kind) {
                world.expedition.say("The guardian stays dormant. Defeat more guardians first.");
                return true;
            }
            if world.rules.systems.enabled("boss_phases") {
                let cell = (relic.pos / world.voxel_scale.meters()).floor().as_ivec3();
                let lit = crate::world::block_light::level_at(world, cell) >= 8;
                let (_, actions) = bosses::phase_actions(lit, (1..=12).any(|dy| world.get(cell + glam::IVec3::new(0, dy, 0)).is_opaque()), true, u32::MAX);
                if actions.is_empty() {
                    world.expedition.say("The guardian stays dormant.");
                    return true;
                }
            }
            // Keep actor lifetime and death cleanup in the parent adventure system.
            if self.spawn_boss(world, &relic, eye) {
                self.add_relic_flags(i, AWAKENED);
                sound(&mut self.sounds, Cue::Warning, Some(relic.pos), 1.0);
            } else {
                world.expedition.say("The guardian cannot awaken here yet. Clear open ground around the reliquary and try again.");
            }
            return true;
        }

        // focused_relic validated the table index and the discovery bit width.
        let color = spell_color(inscriptions::INSCRIPTIONS[relic.kind as usize].spell);
        let weapon = match relic.kind {
            3 => 3,
            8 => 4,
            _ => 0,
        };
        if weapon > 0 && !self.owns_weapon(weapon) {
            use super::super::inventory::{Item, ItemStack};
            let item = Item::Weapon(weapon as u8);
            let (inserted, _) = world.inventory.try_insert(ItemStack::new(item, 1));
            if inserted == 0 {
                world
                    .expedition
                    .say("Make one inventory slot available before claiming this weapon.");
                return true;
            }
            world.inventory.notify_pickup(item, 1);
            self.add_weapon(weapon);
        }
        self.add_relic_flags(i, CLAIMED | PHYSICAL);
        // Area gates: tell the player once when this defeat opens a gated area.
        let area_rule = world.rules.systems.enabled("boss_area_gate");
        if !boss_states::areas_opened_by(relic.kind, &self.defeated_reward_kinds(world), area_rule).is_empty() {
            world.expedition.say("Another dormant guardian can now awaken.");
        }
        self.respawn_point = Some(relic.pos + stand_up(world, relic.pos) * 0.45);
        self.health = self.max_health();
        self.mana = self.max_mana();
        self.discoveries |= 1 << relic.kind;
        self.sigils |= quest::sigil(relic.kind);
        if relic.kind == 5 {
            self.rare_spells |= 1 << 6;
        }
        if relic.kind == 8 {
            self.rare_spells |= 1 << 7;
        }
        self.reward = Some(Reward {
            name: match relic.kind {
                0 if rescued => "Lanterncap freed",
                3 => "Cinderbrand recovered",
                5 => "Rift well recovered",
                8 => "Prism Facet · Levitation Unlocked",
                10 => "Keeper's passage recovered",
                _ => "Inscription recovered",
            },
            items: Vec::new(),
            seconds: 10.0,
            discovery: Some(relic.kind),
        });
        sound(&mut self.sounds, Cue::Treasure, None, 0.9);
        let up = stand_up(world, relic.pos);
        self.pickup_burst(relic.pos + up * 0.8, color);
        self.effect(relic.pos + up, color, 1.5);
        true
    }

    pub(super) fn spawn_boss(&mut self, world: &World, relic: &Reliquary, eye: Vec3) -> bool {
        if !self.valid_relic_kind(relic.kind)
            || !finite_position(relic.pos)
            || !finite_position(eye)
        {
            return false;
        }
        let kind = bosses::kind(relic.kind);
        if kind == 0 {
            return false;
        }
        if world.rules.systems.enabled("magic") {
            use crate::world::factory::chips::sequence as seq;
            // Arena rules: every step of boss_encounter must open. The site is
            // standing (valid relic) and engaging, so lit/sealed/engaged hold
            // until per-arena state exists; a missing or blocked row refuses.
            if let Some(s) = seq::sequences().iter().find(|s| s.id == "boss_encounter") {
                let c = seq::Conditions { arena_lit: true,
                    // Sealed floor: the boss needs clear space at the relic.
                    arena_sealed: free(world, relic.pos, kind),
                    boss_engaged: true,
                    // Mastery follows performed experiments, not read pages.
                    research_met: world.factory.chips.production.demonstrated(0, 1),
                    // No defeat tracker yet: tier gates stay open until one exists.
                    boss_tier: u8::MAX,
                    ..Default::default() };
                let (mut p, mut stock) = (0usize, 0u32);
                for _ in 0..s.steps.len() {
                    let (n, blocked) = seq::advance(s, p, &mut stock, c);
                    if blocked.is_some() { return false; }
                    p = n;
                }
            }
        }
        if world.rules.systems.enabled("automation") {
            use crate::world::factory::chips::sequence as seq;
            // Chaos island relics (high altitude) need demonstrated research.
            for d in seq::chaos_islands().iter().filter(|d| relic.pos.y >= d.min_alt as f32) {
                if let Some(s) = seq::sequences().iter().find(|s| s.id == "chaos_island_open") {
                    let c = seq::Conditions { arena_lit: true, arena_sealed: free(world, relic.pos, kind),
                        boss_engaged: true,
                        research_met: world.factory.chips.production.demonstrated(d.research_op, d.research_needed),
                        ..Default::default() };
                    let (mut p, mut stock) = (0usize, 0u32);
                    for _ in 0..s.steps.len() {
                        let (n, blocked) = seq::advance(s, p, &mut stock, c);
                        if blocked.is_some() { return false; }
                        p = n;
                    }
                }
            }
        }
        if let Some(enemy) = self
            .enemies
            .iter()
            .find(|enemy| enemy.site == relic.site && enemy.slot == 3)
        {
            // A corpse or unrelated occupant is not a successful awakening.
            // Leave its removal and defeat bookkeeping to the existing owner.
            return enemy.kind == kind && enemy.health > 0.0;
        }
        if self.enemies.iter().filter(|e|e.habitat.is_none()).count() >= MAX_ENEMIES {
            return false;
        }
        if kind == tollkeeper::KIND
            && let Some(saved) = self.tollkeepers.get(&relic.site) {
                let mut enemy=Enemy::new(relic.site,3,kind,relic.pos,0);
                tollkeeper::restore(&mut enemy,saved);
                if !free(world,enemy.pos,kind) { return false; }
                self.enemies.push(enemy);
                return true;
            }
        if kind == engine::KIND && let Some(saved) = self.engines.get(&relic.site) {
            let mut enemy = Enemy::new(relic.site, 3, kind, relic.pos, 0);
            engine::restore(&mut enemy, saved);
            // Never move a trapped or blocked saved machine to a fresh spawn.
            self.enemies.push(enemy);
            return true;
        }
        if observatory::is_site(relic.site) {
            return observatory::spawn(self, world, eye);
        }
        for i in 0..24 {
            let a = i as f32 * 2.4;
            let p = relic.pos + Vec3::new(a.cos(), 0.0, a.sin()) * (4.0 + (i / 8) as f32);
            for dy in [0.0, 0.5, 1.0, -0.5, -1.0] {
                let q = p + Vec3::Y * dy;
                if (q - eye).length_squared() > 2.5 * 2.5
                    && factory::solid_point(world, q - Vec3::Y * 0.2)
                    && free(world, q, kind)
                {
                    let menace = if kind == tollkeeper::KIND || kind == engine::KIND { 0 } else if kind == 8 {
                        (relic
                            .site
                            .x
                            .unsigned_abs()
                            .wrapping_add(relic.site.y.unsigned_abs())
                            % 3) as u8
                    } else {
                        3
                    };
                    self.enemies
                        .push(Enemy::new(relic.site, 3, kind, q, menace));
                    return true;
                }
            }
        }
        false
    }

    pub(super) fn relic_models(&self, m: &mut Model, shell: Option<u32>, eye: Vec3, lanterncap: bool) {
        use std::f32::consts::{FRAC_PI_2, TAU};

        self.station_models(m);
        for r in &self.reliquaries {
            if !self.valid_relic_kind(r.kind) {
                continue;
            }
            let frame = shell.and_then(|version| {
                let up = (-engine_worldgen::manyfold::acceleration_for(version, r.pos)).try_normalize()?;
                Some(Quat::from_rotation_arc(Vec3::Y, up))
            }).unwrap_or(Quat::IDENTITY);
            let loc = |p: Vec3| r.pos + frame * p;
            let state = self.relic_state(r);
            let recovered = state & CLAIMED != 0;
            let color = if r.site == IVec3::ZERO && self.heart_restored() {
                [1.0, 0.7, 0.3]
            } else if recovered {
                [0.20, 0.23, 0.25]
            } else {
                spell_color(inscriptions::INSCRIPTIONS[r.kind as usize].spell)
            };
            m.cuboid(
                loc(Vec3::Y * 0.15),
                Vec3::new(0.8, 0.3, 0.8),
                frame,
                [0.22, 0.23, 0.25],
                0.0,
            );
            m.cuboid(
                loc(Vec3::Y * 0.45),
                Vec3::new(0.48, 0.3, 0.48),
                frame,
                [0.35, 0.32, 0.26],
                0.0,
            );
            for i in 0..4 {
                let a = i as f32 * FRAC_PI_2;
                let (sin_a, cos_a) = a.sin_cos();
                let p = loc(Vec3::new(cos_a * 0.35, 0.64, sin_a * 0.35));
                m.orb(p, 0.045, color, if recovered { 0.0 } else { 1.2 });
            }
            if r.site == IVec3::ZERO && recovered {
                // Three sockets make the expedition progress tangible in the workshop.
                for (i, bit) in [1, 2, 4].into_iter().enumerate() {
                    let c = bosses::color(6 + i as u32);
                    m.orb(
                        loc(Vec3::new((i as f32 - 1.0) * 0.27, 0.85, 0.0)),
                        0.10,
                        c,
                        if self.sigils & bit != 0 { 1.8 } else { 0.0 },
                    );
                }
                if self.heart_restored() {
                    m.orb(loc(Vec3::Y * 1.2), 0.2, color, 2.5);
                }
            }
            if lanterncap && self.companion.is_none() && workshop_relic(r) {
                let cap = growth::Companion::juvenile(growth::lanterncap::ID, loc(Vec3::Y * 0.80));
                cap.model(m, self.time, eye);
            }
            if !recovered {
                // A loose fog of voxels waiting on the relic. Claiming it throws them outward.
                for i in 0..14 {
                    let seed = i as f32 * 2.399963;
                    let t = self.time * (0.28 + (i % 4) as f32 * 0.05);
                    let rad = 0.12 + (seed.sin() * 0.5 + 0.5) * 0.5;
                    let y = 0.45 + ((t * 1.7 + seed).sin() * 0.5 + 0.5) * 0.7;
                    let a = seed + t * (0.4 + (i % 3) as f32 * 0.15);
                    let (sin_a, cos_a) = a.sin_cos();
                    let at = loc(Vec3::new(cos_a * rad, y, sin_a * rad));
                    let spin = frame * Quat::from_rotation_y(t + seed) * Quat::from_rotation_x(seed);
                    m.glow_voxel(
                        at,
                        Vec3::splat(0.026 + (i % 3) as f32 * 0.01),
                        spin,
                        color,
                        2.2,
                        0.7,
                    );
                }
                let p = loc(Vec3::Y * (0.96 + (self.time * 1.6).sin() * 0.045));
                let rot = frame * Quat::from_rotation_y(self.time * 0.4);
                if r.kind == 3 || r.kind == 8 {
                    m.cuboid(p, Vec3::new(0.07, 0.63, 0.04), rot, color, 0.6);
                    m.cuboid(
                        p - frame * Vec3::Y * 0.23,
                        Vec3::new(0.3, 0.05, 0.08),
                        rot,
                        [0.7, 0.48, 0.19],
                        0.0,
                    );
                } else {
                    for side in [-1.0, 1.0] {
                        let q = p + rot * Vec3::new(side * 0.14, 0.0, 0.0);
                        m.cuboid(
                            q,
                            Vec3::new(0.27, 0.045, 0.34),
                            rot * Quat::from_rotation_z(side * 0.18),
                            [0.8, 0.76, 0.62],
                            0.0,
                        );
                    }
                    let spine = rot * (Vec3::Z * 0.18);
                    m.beam(p - spine, p + spine, 0.025, color, 1.0);
                }
                // Noita-inspired floating 3D pixel-voxel temple glyphs and rising sanctum motes
                for g in 0..3 {
                    let ga = self.time * 0.65 + g as f32 * (TAU / 3.0);
                    let (sin_ga, cos_ga) = ga.sin_cos();
                    let gp = loc(Vec3::new(
                        cos_ga * 0.56,
                        1.18 + (self.time * 1.9 + g as f32).sin() * 0.07,
                        sin_ga * 0.56,
                    ));
                    m.temple_glyph(
                        gp,
                        frame * Quat::from_rotation_y(-ga + FRAC_PI_2),
                        r.kind + g,
                        0.024,
                        color,
                        3.2,
                        0.72,
                    );
                }
                for m_idx in 0..12 {
                    let ma = self.time * 1.1 + m_idx as f32 * 2.39996;
                    let (sin_ma, cos_ma) = ma.sin_cos();
                    let radius = 0.32 + (m_idx % 3) as f32 * 0.12;
                    let rise = (self.time * 0.48 + m_idx as f32 * 0.17).rem_euclid(1.65);
                    let mp = loc(Vec3::new(cos_ma * radius, 0.45 + rise, sin_ma * radius));
                    // Fade geometry and glow together at both ends of the height wrap.
                    let phase = rise / 1.65;
                    let envelope = (1.0 - (phase * 2.0 - 1.0).abs()).clamp(0.0, 1.0);
                    let fade = envelope * envelope * (3.0 - 2.0 * envelope);
                    if fade <= f32::EPSILON {
                        continue;
                    }
                    m.glow_voxel(
                        mp,
                        Vec3::splat(0.028 * fade),
                        frame * Quat::from_rotation_y(ma),
                        color,
                        3.4,
                        0.75 * fade,
                    );
                }
                if matches!(
                    stage_for(r, state),
                    RelicStage::Sealed | RelicStage::Dormant | RelicStage::Awakened
                ) {
                    for i in 0..4 {
                        let a = i as f32 * FRAC_PI_2 + self.time * 0.3;
                        let (sin_a, cos_a) = a.sin_cos();
                        m.glow_beam(
                            loc(Vec3::new(cos_a * 0.4, 0.55, sin_a * 0.4)),
                            loc(Vec3::Y * 1.45),
                            0.016,
                            color,
                            1.8,
                            0.56,
                        );
                    }
                }
            }
        }
    }
}

pub fn interact(world: &mut World, player: &Player) -> bool {
    let scale = world.voxel_scale.meters();
    let mut adventure = std::mem::take(&mut world.adventure);
    let used = adventure.interact_relic(
        world,
        player.pos * scale,
        player.eye(world.voxel_scale) * scale,
        player.forward_dir(),
    );
    world.adventure = adventure;
    used
}
