//! Solo chat uses the same history widget as network chat and the same command
//! grammar as the host (`engine_net::commands`). World changes go through
//! `world_commands`, so a command behaves the same alone and online.
use crate::{egui_ui::UiAction, player::Player, social::Social, world::{World, DayNightCycle, rules::GameMode}, world_commands};
use engine_net::{commands::{self, Command, Effect, ServerView}, protocol::{ChatKind, PlayerId}};

const SOLO: PlayerId = 0;
const HELP: &str = "/gamemode survival|creative|adventure|spectator · /gamerule keepInventory true|false · /time set day|noon|night|midnight|ticks · /time add ticks · /weather clear|rain|thunder · /tp x y z (supports ~) · /give item [count] · /summon creature · /worldborder metres|off · /effect give name seconds [level] · /effect clear · /seed · /mill build|status|load|bake|collect · /save-all · /me text · /emote [slot|id] · /emote bind slot id · /emote reset · /access [rule] [role] · /access log";

pub fn execute(line: &str, chat: &mut Social, world: &mut World, player: &mut Player, clock: &mut DayNightCycle) -> UiAction {
    if !line.starts_with('/') {
        chat.push_text(ChatKind::Say, format!("<You> {line}"));
        return UiAction::None;
    }
    let (action, replies) = command(line, world, player, clock);
    for text in replies {
        chat.push_text(ChatKind::System, text);
    }
    action
}

#[derive(serde::Deserialize)]
struct EmoteRow {
    id: String,
    label: String,
    text: String,
    /// Optional body clip id played with the emote; absent keeps the chat line only.
    #[serde(default)]
    clip: Option<String>,
}

/// Clip id of the most recent emote, taken once by the body animation owner.
static PENDING_EMOTE_CLIP: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Returns the queued clip id without clearing it.
pub fn peek_emote_clip() -> Option<String> {
    PENDING_EMOTE_CLIP.lock().ok().and_then(|c| c.clone())
}

/// Emote row ids that carry a body clip, as (id, clip), in table order.
pub fn emote_clip_rows() -> Vec<(String, String)> {
    EMOTES.iter().filter_map(|r| r.clip.as_ref().map(|c| (r.id.clone(), c.clone()))).collect()
}

/// Returns and clears the clip id queued by the last `/emote`.
pub fn take_emote_clip() -> Option<String> {
    PENDING_EMOTE_CLIP.lock().ok().and_then(|mut c| c.take())
}

static EMOTES: std::sync::LazyLock<Vec<EmoteRow>> = std::sync::LazyLock::new(|| {
    ron::from_str(include_str!("../../../assets/emotes.ron")).unwrap_or_default()
});

/// Session slot remaps as (slot index, emote row index).
static EMOTE_BINDS: std::sync::Mutex<Vec<(usize, usize)>> = std::sync::Mutex::new(Vec::new());

/// `/emote` lists the wheel slots; `/emote <id>` shows the gesture as an action line.
fn emote(wanted: &str) -> String {
    let wanted = wanted.to_lowercase();
    if let Some(rest) = wanted.strip_prefix("bind ") {
        let mut parts = rest.split_whitespace();
        let slot = parts.next().and_then(|n| n.parse::<usize>().ok()).and_then(|n| n.checked_sub(1));
        let row = parts.next().and_then(|id| EMOTES.iter().position(|r| r.id == id));
        return match (slot, row) {
            (Some(slot), Some(row)) if slot < EMOTES.len() => {
                if let Ok(mut map) = EMOTE_BINDS.lock() {
                    map.retain(|(s, _)| *s != slot);
                    map.push((slot, row));
                }
                format!("Slot {} bound to {}", slot + 1, EMOTES[row].id)
            }
            _ => "Usage: /emote bind <slot> <id>".to_owned(),
        };
    }
    if wanted == "reset" {
        if let Ok(mut map) = EMOTE_BINDS.lock() {
            map.clear();
        }
        return "Emote slots reset".to_owned();
    }
    let bound = |i: usize| EMOTE_BINDS.lock().ok().and_then(|m| m.iter().find(|(s, _)| *s == i).map(|(_, r)| *r)).unwrap_or(i);
    let slot = wanted.parse::<usize>().ok().and_then(|n| n.checked_sub(1)).and_then(|i| EMOTES.get(bound(i)));
    match slot.or_else(|| EMOTES.iter().find(|row| row.id == wanted || row.label.to_lowercase() == wanted)) {
        Some(row) => {
            if let (Some(clip), Ok(mut pending)) = (row.clip.clone(), PENDING_EMOTE_CLIP.lock()) {
                *pending = Some(clip);
            }
            format!("* You {}", row.text)
        }
        None => {
            let ids: Vec<String> = (0..EMOTES.len()).map(|i| format!("{} {}", i + 1, EMOTES[bound(i).min(EMOTES.len() - 1)].id)).collect();
            format!("Emotes: {}", ids.join(", "))
        }
    }
}

/// Solo session as the shared command layer sees it: one player who is the operator.
struct Solo {
    mode: GameMode,
    time: f32,
    seed: u64,
}

impl ServerView for Solo {
    fn players(&self) -> Vec<(PlayerId, String)> {
        vec![(SOLO, "You".to_owned())]
    }
    fn is_op(&self, _: PlayerId) -> bool {
        true
    }
    fn gamemode(&self, _: PlayerId) -> commands::GameMode {
        match self.mode {
            GameMode::Survival => commands::GameMode::Survival,
            GameMode::Creative => commands::GameMode::Creative,
            GameMode::Adventure => commands::GameMode::Adventure,
            GameMode::Spectator => commands::GameMode::Spectator,
        }
    }
    fn time_of_day(&self) -> f32 {
        self.time
    }
    fn seed(&self) -> u64 {
        self.seed
    }
    fn supports(&self, _: commands::GameMode) -> bool {
        true
    }
}

/// Block reads for one script tick, relative to the cell at the player's feet.
struct ScriptCells<'a> {
    world: &'a World,
    origin: glam::IVec3,
    reach: i32,
}

impl ScriptCells<'_> {
    fn cell(&self, dx: i32, dy: i32) -> Option<glam::IVec3> {
        (dx.abs() <= self.reach && dy.abs() <= self.reach).then(|| self.origin + glam::IVec3::new(dx, dy, 0))
    }
}

impl crate::world::factory::script::Snapshot for ScriptCells<'_> {
    fn query(&self, id: u8, a: [i32; 2]) -> i32 {
        match (id, self.cell(a[0], a[1])) {
            (0, Some(p)) => self.world.get(p).as_u32() as i32,
            _ => 0,
        }
    }
}

/// `/script <program>`: parses the text form and runs one tick of it. Reads
/// see the world as it was before the tick; block changes apply afterwards,
/// in program order, and only with creative tools.
fn script(world: &mut World, player: &Player, src: &str) -> String {
    use crate::world::factory::script::{self, Fault};
    if !world.rules.systems.enabled("script_computer") {
        return "Scripts: Off in this world".to_owned();
    }
    if src.is_empty() {
        return "/script set <name> = <value> · if <test> then … else … end · act set_block(x, y, block) · /script nodes int(2) int(3) add(0, 1) set(x, 2) · /script check <program> · /script cost <program> · /script convert <program> · /script limits · /script install <program> · /script list · /script edit <number> <program> · /script remove <number> · /script status · /script status <number> · /script show · /script show <number> · /script show nodes · /script show nodes <number> · /script saved · /script reset · /script stop".to_owned();
    }
    let fault = |f: Fault| match f {
        Fault::Parse => "Script: Syntax error",
        Fault::Fuel => "Script: Out of fuel",
        Fault::Depth => "Script: Nested too deep",
        Fault::Arith => "Script: Arithmetic error",
    }.to_owned();
    let (reach, max_ticks) = script::limits().map_or((0, 0), |l| (l.reach_cells, l.max_run_ticks));
    // Installed programs keep running with the fixed machine step until
    // stopped. Each checkpoint keeps their text form and origin in the
    // world's `scripts.ron`, with variables, counters and any fault.
    // `saved` checks in memory that what a checkpoint would write reads back
    // the same; it writes nothing.
    if src == "saved" {
        let (kept, same) = script::round_trip(&world.factory.scripts);
        return format!("Script: Saved {kept} of {} · State kept {same}", world.factory.scripts.len());
    }
    if src == "stop" {
        let n = world.factory.scripts.len();
        world.factory.scripts.clear();
        return format!("Script: Stopped {n}");
    }
    if src == "status" {
        let n = world.factory.scripts.len();
        return match world.factory.scripts.last() {
            None => "Script: Installed 0".to_owned(),
            Some(s) => match s.vm.fault {
                Some(f) => format!("{} · Installed {n} · Ticks {}", fault(f), s.ticks),
                None => format!("Script: Installed {n} · Ticks {} · Requests {} · Result {}", s.ticks, s.requests, s.vm.vars[0]),
            },
        };
    }
    // `status <number>` is the detail view of one installed program by its
    // `/script list` row: its cell, fault or progress, the statement it resumes
    // at, and every variable that is not zero (named `v<slot>` as in `show`).
    if let Some(rest) = src.strip_prefix("status ").map(str::trim) {
        let n = world.factory.scripts.len();
        if n == 0 {
            return "Script: Installed 0".to_owned();
        }
        let slot = rest.parse::<usize>().ok().filter(|i| *i >= 1 && *i <= n);
        let Some((slot, s)) = slot.and_then(|i| world.factory.scripts.get(i - 1).map(|s| (i, s))) else {
            return format!("/script status <number 1-{n}> · Installed {n}");
        };
        let state = match s.vm.fault {
            Some(f) => fault(f),
            None => "Script: Running".to_owned(),
        };
        let [x, y, z] = s.origin;
        let mut out = format!(
            "{state} · Program {slot} of {n} · Cell {x} {y} {z} · Step {} of {} · Ticks {} · Requests {}",
            s.vm.pc, s.program.code.len(), s.ticks, s.requests
        );
        for (i, v) in s.vm.vars.iter().enumerate().filter(|(_, v)| **v != 0) {
            out.push_str(&format!(" · v{i} {v}"));
        }
        return out;
    }
    // The newest installed program written back in the text form, whichever
    // front end it came from.
    // `show nodes` writes the same program as the node list, ready to paste
    // after `/script edit <number>`. A number after either form picks one
    // installed program by its `/script list` row instead of the newest.
    if let Some(rest) = src.strip_prefix("show").filter(|r| r.is_empty() || r.starts_with(' ')).map(str::trim) {
        let (nodes, index) = match rest.strip_prefix("nodes") {
            Some(r) if r.is_empty() || r.starts_with(' ') => (true, r.trim()),
            _ => (false, rest),
        };
        let n = world.factory.scripts.len();
        if n == 0 {
            return "Script: Installed 0".to_owned();
        }
        let slot = if index.is_empty() { Some(n) } else { index.parse::<usize>().ok().filter(|i| *i >= 1 && *i <= n) };
        let Some(s) = slot.and_then(|i| world.factory.scripts.get(i - 1)) else {
            return format!("/script show <number 1-{n}> · /script show nodes <number 1-{n}> · Installed {n}");
        };
        let text = if nodes { script::to_nodes(&s.program) } else { script::to_text(&s.program) };
        return match text {
            Some(text) if text.is_empty() => "Script: Empty program".to_owned(),
            Some(text) if nodes => format!("Script: nodes {text}"),
            Some(text) => format!("Script: {text}"),
            None => fault(Fault::Parse),
        };
    }
    // A faulted program stays stopped until it is restarted from its first step.
    if src == "reset" {
        for s in &mut world.factory.scripts {
            s.vm = script::Vm::default();
            s.wait = 0;
            s.ticks = 0;
            s.requests = 0;
        }
        return format!("Script: Restarted {}", world.factory.scripts.len());
    }
    // One line per installed program, numbered from 1 in install order, with
    // its fault or its progress.
    if src == "list" {
        if world.factory.scripts.is_empty() {
            return "Script: Installed 0".to_owned();
        }
        let rows: Vec<String> = world.factory.scripts.iter().enumerate().map(|(i, s)| match s.vm.fault {
            Some(f) => format!("{} {} · Ticks {}", i + 1, fault(f), s.ticks),
            None => format!("{} Running · Ticks {} · Requests {} · Result {}", i + 1, s.ticks, s.requests, s.vm.vars[0]),
        }).collect();
        return format!("Script: {}", rows.join(" | "));
    }
    // `limits` lists what an editor needs before a program is written: the
    // caps and every query and action name with its argument count, straight
    // from `assets/script_limits.ron`.
    if src == "limits" {
        let Some(l) = script::limits() else {
            return fault(Fault::Parse);
        };
        let calls = |rows: &[script::Call]| rows.iter().map(|c| match c.cooldown_ticks {
            0 => format!("{}/{}", c.name, c.args),
            w => format!("{}/{} wait {w}", c.name, c.args),
        }).collect::<Vec<_>>().join(", ");
        return format!(
            "Script: Fuel {} · Depth {} · Statements {} · Requests {} · Reach {} · Queries {} · Actions {}",
            l.fuel_per_tick, l.max_expr_depth, l.max_stmts, l.max_actions_per_tick, l.reach_cells, calls(&l.queries), calls(&l.actions)
        );
    }
    // `check <program>` parses either front end and runs nothing: the editor's
    // dry run. Nothing installed changes.
    if let Some(body) = src.strip_prefix("check ").map(str::trim) {
        return match script::parse_front(body) {
            Ok(p) => format!("Script: Valid · Statements {} of {}", p.code.len(), script::limits().map_or(0, |l| l.max_stmts)),
            Err(f) => fault(f),
        };
    }
    // `cost <program>` parses either front end and reports the most fuel one
    // tick can spend against the per-tick allowance, without running anything:
    // the editor's warning before a program is installed.
    if let Some(body) = src.strip_prefix("cost ").map(str::trim) {
        return match script::parse_front(body) {
            Ok(p) => {
                let (cost, fuel) = (script::worst_fuel(&p), script::limits().map_or(0, |l| l.fuel_per_tick));
                let verdict = if cost <= fuel { "Fits one tick" } else { "Can run out of fuel" };
                format!("Script: Fuel {cost} of {fuel} · {verdict}")
            }
            Err(f) => fault(f),
        };
    }
    // `convert <program>` shows a program in the other view without running
    // or installing it: text becomes a node list and a node list becomes text.
    if let Some(body) = src.strip_prefix("convert ").map(str::trim) {
        return match script::convert(body) {
            Ok((_, text)) if text.is_empty() || text == "nodes " => "Script: Empty program".to_owned(),
            Ok((_, text)) => format!("Script: {text}"),
            Err(f) => fault(f),
        };
    }
    // `node <number> <node> <value>` changes one constant node of an installed
    // program, numbered as in `show nodes`. The program keeps its cell and
    // restarts from the first step; a failed change leaves it running.
    if let Some(rest) = src.strip_prefix("node ").map(str::trim) {
        let n = world.factory.scripts.len();
        let mut parts = rest.split_whitespace();
        let slot = parts.next().and_then(|t| t.parse::<usize>().ok()).filter(|i| *i >= 1 && *i <= n);
        let node = parts.next().and_then(|t| t.parse::<usize>().ok());
        let value = parts.next().and_then(|t| t.parse::<i32>().ok());
        let (Some(slot), Some(node), Some(value), None) = (slot, node, value, parts.next()) else {
            return format!("/script node <number 1-{n}> <node> <value> · Installed {n}");
        };
        let Some(s) = world.factory.scripts.get_mut(slot - 1) else {
            return format!("/script node <number 1-{n}> <node> <value> · Installed {n}");
        };
        return match script::set_node_int(&s.program, node, value) {
            Ok(program) => {
                s.program = program;
                s.vm = script::Vm::default();
                s.wait = 0;
                s.ticks = 0;
                s.requests = 0;
                format!("Script: Node {node} set to {value} · Program {slot} restarted")
            }
            Err(_) => format!("Script: Node {node} is not a number node · Program {slot} unchanged"),
        };
    }
    // `op <number> <node> <kind>` changes one two-input node of an installed
    // program to another kind, keeping its wires. Same restart rule as `node`.
    if let Some(rest) = src.strip_prefix("op ").map(str::trim) {
        let n = world.factory.scripts.len();
        let kinds = script::NODE_OPS.join("|");
        let mut parts = rest.split_whitespace();
        let slot = parts.next().and_then(|t| t.parse::<usize>().ok()).filter(|i| *i >= 1 && *i <= n);
        let node = parts.next().and_then(|t| t.parse::<usize>().ok());
        let kind = parts.next().filter(|k| script::NODE_OPS.contains(k));
        let (Some(slot), Some(node), Some(kind), None) = (slot, node, kind, parts.next()) else {
            return format!("/script op <number 1-{n}> <node> <{kinds}> · Installed {n}");
        };
        let Some(s) = world.factory.scripts.get_mut(slot - 1) else {
            return format!("/script op <number 1-{n}> <node> <{kinds}> · Installed {n}");
        };
        return match script::set_node_op(&s.program, node, kind) {
            Ok(program) => {
                s.program = program;
                s.vm = script::Vm::default();
                s.wait = 0;
                s.ticks = 0;
                s.requests = 0;
                format!("Script: Node {node} changed to {kind} · Program {slot} restarted")
            }
            Err(_) => format!("Script: Node {node} is not a two-input node · Program {slot} unchanged"),
        };
    }
    // `swap <number> <node>` exchanges the two wires of one two-input node of
    // an installed program, keeping its kind. Same restart rule as `node`.
    if let Some(rest) = src.strip_prefix("swap ").map(str::trim) {
        let n = world.factory.scripts.len();
        let mut parts = rest.split_whitespace();
        let slot = parts.next().and_then(|t| t.parse::<usize>().ok()).filter(|i| *i >= 1 && *i <= n);
        let node = parts.next().and_then(|t| t.parse::<usize>().ok());
        let (Some(slot), Some(node), None) = (slot, node, parts.next()) else {
            return format!("/script swap <number 1-{n}> <node> · Installed {n}");
        };
        let Some(s) = world.factory.scripts.get_mut(slot - 1) else {
            return format!("/script swap <number 1-{n}> <node> · Installed {n}");
        };
        return match script::swap_node_inputs(&s.program, node) {
            Ok(program) => {
                s.program = program;
                s.vm = script::Vm::default();
                s.wait = 0;
                s.ticks = 0;
                s.requests = 0;
                format!("Script: Node {node} inputs swapped · Program {slot} restarted")
            }
            Err(_) => format!("Script: Node {node} is not a two-input node · Program {slot} unchanged"),
        };
    }
    // `edit <number> <program>` swaps one installed program in place: it keeps
    // its cell and restarts from the first step. A program that does not parse
    // leaves the old one running.
    if let Some(rest) = src.strip_prefix("edit ").map(str::trim) {
        let n = world.factory.scripts.len();
        let (index, body) = rest.split_once(' ').unwrap_or((rest, ""));
        let slot = index.parse::<usize>().ok().filter(|i| *i >= 1 && *i <= n);
        let (Some(slot), false) = (slot, body.trim().is_empty()) else {
            return format!("/script edit <number 1-{n}> <program> · Installed {n}");
        };
        let program = match script::parse_front(body.trim()) {
            Ok(program) => program,
            Err(f) => return format!("{} · Program {slot} unchanged", fault(f)),
        };
        if let Some(s) = world.factory.scripts.get_mut(slot - 1) {
            s.program = program;
            s.vm = script::Vm::default();
            s.wait = 0;
            s.ticks = 0;
            s.requests = 0;
        }
        return format!("Script: Edited {slot} of {n}");
    }
    // `remove <number>` stops one installed program; later ones move down.
    if let Some(rest) = src.strip_prefix("remove ").map(str::trim) {
        let n = world.factory.scripts.len();
        return match rest.parse::<usize>().ok().filter(|i| *i >= 1 && *i <= n) {
            Some(slot) => {
                world.factory.scripts.remove(slot - 1);
                format!("Script: Removed {slot} · Installed {}", n - 1)
            }
            None => format!("/script remove <number 1-{n}> · Installed {n}"),
        };
    }
    if let Some(body) = src.strip_prefix("install ").map(str::trim) {
        let max = script::limits().map_or(0, |l| l.max_installed as usize);
        if world.factory.scripts.len() >= max {
            return format!("Script: Limit {max} installed · /script stop");
        }
        let program = match script::parse_front(body) {
            Ok(program) => program,
            Err(f) => return fault(f),
        };
        world.factory.scripts.push(script::Running {
            origin: player.pos.floor().as_ivec3().to_array(),
            program,
            vm: script::Vm::default(),
            wait: 0,
            ticks: 0,
            requests: 0,
        });
        return format!("Script: Installed {} of {max}", world.factory.scripts.len());
    }
    // `repeat <ticks> <program>` steps the same program state several ticks,
    // so yields resume and action cooldowns count down.
    let (ticks, src) = match src.strip_prefix("repeat ").map(str::trim_start) {
        Some(rest) => {
            let (count, body) = rest.split_once(' ').unwrap_or((rest, ""));
            match count.parse::<u16>() {
                Ok(n) if n >= 1 && n <= max_ticks && !body.trim().is_empty() => (Some(n), body.trim()),
                _ => return format!("/script repeat <ticks 1-{max_ticks}> <program>"),
            }
        }
        None => (None, src),
    };
    let program = match script::parse_front(src) {
        Ok(program) => program,
        Err(f) => return fault(f),
    };
    let origin = player.pos.floor().as_ivec3();
    let creative = world.rules.mode.creative_tools();
    let mut vm = script::Vm::default();
    let mut requests = Vec::new();
    let mut requested = 0usize;
    for _ in 0..ticks.unwrap_or(1) {
        requests.clear();
        let cells = ScriptCells { world, origin, reach };
        script::tick(&mut vm, &program, &cells, &mut requests);
        if let Some(f) = vm.fault {
            return fault(f);
        }
        let edits: Vec<_> = requests.iter()
            .filter(|r| r.kind == 0 && r.a[2] >= 0)
            .filter_map(|r| Some((cells.cell(r.a[0], r.a[1])?, crate::world::BlockId::from_u32(r.a[2] as u32))))
            .collect();
        requested += edits.len();
        if creative && !edits.is_empty() {
            world.set_many(&edits);
        }
    }
    let result = vm.vars[0];
    if let Some(n) = ticks {
        let set = if creative { requested } else { 0 };
        return format!("Script: Result {result} · Ticks {n} · Requests {requested} · Blocks set {set}");
    }
    match (creative, requested) {
        (false, n) if n > 0 => format!("Script: Result {result} · Blocks set 0 · Creative only: {n} not set"),
        (_, n) => format!("Script: Result {result} · Blocks set {n}"),
    }
}

#[derive(serde::Deserialize, Clone, Copy)]
enum AccessRole { Guest, Member, Admin, Owner }

#[derive(serde::Deserialize)]
struct AccessRow {
    id: String,
    label: String,
    min_role: AccessRole,
    #[serde(default)]
    needs_key_item: Option<String>,
    #[serde(default)]
    log: bool,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    lockout: u32,
    #[serde(default)]
    alarm: u32,
}

#[derive(serde::Deserialize)]
struct SecurityFile {
    rules: Vec<AccessRow>,
    handshake_ticks: u32,
    replay_window: u32,
    #[serde(default)]
    field_pass: Option<String>,
    #[serde(default)]
    machine_place: Option<String>,
    #[serde(default)]
    machine_dismantle: Option<String>,
    #[serde(default)]
    machine_use: Option<String>,
}

/// Access rules from `assets/security.ron`; an unreadable file yields no rules.
pub(crate) fn security_table() -> &'static engine_net::security::SecurityTable {
    use engine_net::security::{AccessRule, Role, SecurityTable};
    static TABLE: std::sync::OnceLock<SecurityTable> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let Ok(file) = ron::from_str::<SecurityFile>(include_str!("../../../assets/security.ron")) else {
            return SecurityTable::default();
        };
        let rules = file.rules.into_iter().map(|r| AccessRule {
            id: r.id,
            label: r.label,
            min_role: match r.min_role {
                AccessRole::Guest => Role::Guest,
                AccessRole::Member => Role::Member,
                AccessRole::Admin => Role::Admin,
                AccessRole::Owner => Role::Owner,
            },
            needs_key_item: r.needs_key_item,
            log: r.log,
            code: r.code,
            lockout: r.lockout,
            alarm: r.alarm,
        }).collect();
        SecurityTable { rules, handshake_ticks: file.handshake_ticks, replay_window: file.replay_window, field_pass: file.field_pass,
            machine_place: file.machine_place, machine_dismantle: file.machine_dismantle, machine_use: file.machine_use }
    })
}

/// `/access` lists the rules, `/access log` the world's saved log (`/access log recent` the newest five,
/// `/access log refused` the refused checks, `/access log clear` empties it for Admin or
/// Owner), `/access <rule> [role]` checks one rule,
/// `/access role [role]` shows or sets the role used when a check names none; the role is
/// kept in the world's roster and saved with the world. `/access identity` shows this
/// install's key fingerprint and the role the roster gives it. `/access grant <key> <role>`
/// gives another player's key a role and `/access roster` lists those grants;
/// `/access revoke <key>` removes one. Granting and revoking need the Owner role, or
/// Admin for roles below Admin (`engine_net::security::may_grant`).
fn access(world: &mut World, arg: &str) -> String {
    use engine_net::security::{Decision, LOCAL_PEER, Role, decide_with_code};
    let table = security_table();
    let own_role = world.access_roster.role_of(&LOCAL_PEER);
    if arg.eq_ignore_ascii_case("role") {
        return format!("Access Role: {}", own_role.label());
    }
    if arg.eq_ignore_ascii_case("field") {
        // `/access field`: the rule that lets a player walk through up forcefields
        // (`field_pass` in assets/security.ron) and whether the current role passes.
        return match table.field_rule() {
            Some(rule) => format!("Field Access: {} · Role: {} · {}", rule.label, own_role.label(),
                if table.passes_field(own_role, &world.access_log) { "Passes" } else { "Held" }),
            None => "Field Access: Off".to_owned(),
        };
    }
    if arg.eq_ignore_ascii_case("placing") {
        // `/access placing`: the rule a role must pass to place machines
        // (`machine_place` in assets/security.ron) and whether the current role does.
        return match table.place_rule() {
            Some(rule) => format!("Placing Access: {} · Role: {} · {}", rule.label, own_role.label(),
                if table.may_place(own_role, &world.access_log) { "Allowed" } else { "Refused" }),
            None => "Placing Access: Off".to_owned(),
        };
    }
    if arg.eq_ignore_ascii_case("dismantling") {
        // `/access dismantling`: the rule a role must pass to dismantle machines
        // (`machine_dismantle` in assets/security.ron) and whether the current role does.
        return match table.dismantle_rule() {
            Some(rule) => format!("Dismantling Access: {} · Role: {} · {}", rule.label, own_role.label(),
                if table.may_dismantle(own_role, &world.access_log) { "Allowed" } else { "Refused" }),
            None => "Dismantling Access: Off".to_owned(),
        };
    }
    if arg.eq_ignore_ascii_case("operating") {
        // `/access operating`: the rule a role must pass to operate machine panels
        // (`machine_use` in assets/security.ron) and whether the current role does.
        return match table.use_rule() {
            Some(rule) => format!("Operating Access: {} · Role: {} · {}", rule.label, own_role.label(),
                if table.may_use(own_role, &world.access_log) { "Allowed" } else { "Refused" }),
            None => "Operating Access: Off".to_owned(),
        };
    }
    if arg.eq_ignore_ascii_case("identity") {
        // The install's signing key (the one multiplayer joins with); read only on request.
        return match crate::multiplayer::gameplay::player_key() {
            Ok(key) => format!("Access Identity: {} · Role: {}", key.fingerprint(),
                world.access_roster.role_of_local(&key.public()).label()),
            Err(_) => "Access Identity: Unavailable".to_owned(),
        };
    }
    if let Some(text) = arg.get(..5).filter(|head| head.eq_ignore_ascii_case("role ")).and(arg.get(5..)) {
        let Some(role) = Role::parse(text.trim()) else {
            return format!("Unknown Access Role: {}", text.trim());
        };
        if !world.access_roster.set(LOCAL_PEER, role) {
            return "Access Role: Unavailable".to_owned();
        }
        return format!("Access Role: {}", role.label());
    }
    if arg.eq_ignore_ascii_case("roster") {
        // Roles granted to other players' keys; the local entry is shown by `/access role`.
        let rows: Vec<String> = world.access_roster.entries().iter().filter(|(peer, _)| *peer != LOCAL_PEER)
            .take(8).map(|(peer, role)| format!("{} ({})", engine_net::security::peer_short(peer), role.label()))
            .collect();
        let granted = world.access_roster.entries().iter().filter(|(peer, _)| *peer != LOCAL_PEER).count();
        return if rows.is_empty() { "Access Roster: 0".to_owned() }
            else { format!("Access Roster: {granted} · {}", rows.join(" · ")) };
    }
    if let Some(text) = arg.get(..6).filter(|head| head.eq_ignore_ascii_case("grant ")).and(arg.get(6..)) {
        // `/access grant <64 hex digit key> <role>`: the roster entry is saved with the world.
        let mut parts = text.split_whitespace();
        let (Some(key), Some(role_text), None) = (parts.next(), parts.next(), parts.next()) else {
            return "Access Grant: Key And Role Needed".to_owned();
        };
        let Some(peer) = engine_net::security::parse_peer(key) else {
            return "Unknown Access Key".to_owned();
        };
        let Some(role) = Role::parse(role_text) else {
            return format!("Unknown Access Role: {role_text}");
        };
        if !engine_net::security::may_grant(own_role, world.access_roster.granted(&peer), role) {
            return format!("Access Grant: Refused · Role: {}", own_role.label());
        }
        if !world.access_roster.set(peer, role) {
            return "Access Grant: Roster Full".to_owned();
        }
        return format!("Access Grant: {} · {}", engine_net::security::peer_short(&peer), role.label());
    }
    if let Some(text) = arg.get(..7).filter(|head| head.eq_ignore_ascii_case("revoke ")).and(arg.get(7..)) {
        // `/access revoke <64 hex digit key>`: the player holds the default role again.
        let Some(peer) = engine_net::security::parse_peer(text.trim()) else {
            return "Unknown Access Key".to_owned();
        };
        let Some(held) = world.access_roster.granted(&peer) else {
            return "Access Revoke: No Grant".to_owned();
        };
        if !engine_net::security::may_grant(own_role, Some(held), Role::Guest) {
            return format!("Access Revoke: Refused · Role: {}", own_role.label());
        }
        world.access_roster.remove(&peer);
        return format!("Access Revoke: {}", engine_net::security::peer_short(&peer));
    }
    if arg.is_empty() {
        if table.rules.is_empty() {
            return "Access Rules: None".to_owned();
        }
        // A keypad rule shows that it needs a code, never the code itself.
        let rows: Vec<String> = table.rules.iter().map(|r| match (&r.needs_key_item, r.code.is_some()) {
            (Some(key), true) => format!("{} ({}, {key}, Code)", r.label, r.min_role.label()),
            (Some(key), false) => format!("{} ({}, {key})", r.label, r.min_role.label()),
            (None, true) => format!("{} ({}, Code)", r.label, r.min_role.label()),
            (None, false) => format!("{} ({})", r.label, r.min_role.label()),
        }).collect();
        return format!("Access Rules: {}", rows.join(" · "));
    }
    if arg.eq_ignore_ascii_case("alarms") {
        // `/access alarms`: rules whose newest logged checks reached their alarm count.
        let rows: Vec<String> = table.rules.iter()
            .filter(|r| engine_net::security::alarm_raised(r, &world.access_log))
            .map(|r| format!("{} ({})", r.label, world.access_log.refused_streak(&r.label))).collect();
        return if rows.is_empty() { "Access Alarms: 0".to_owned() }
            else { format!("Access Alarms: {} · {}", rows.len(), rows.join(" · ")) };
    }
    if arg.eq_ignore_ascii_case("signals") {
        // `/access signals`: the level each rule's reader outputs now (0 ready, 1 locked,
        // 2 alarm), without making a check.
        let rows: Vec<String> = table.rules.iter().take(12)
            .map(|r| format!("{} {}", r.label, engine_net::security::rule_state(r, &world.access_log).signal()))
            .collect();
        // While the signal network runs, the level its graphs read on the access channel
        // at the last signal step follows the list.
        let fed = world.factory.signal_display.as_ref()
            .map(|run| format!(" · Signal Channel {}: {}", crate::world::factory::signal::ACCESS_CHANNEL, run.access))
            .unwrap_or_default();
        return if rows.is_empty() { "Access Signals: None".to_owned() }
            else { format!("Access Signals: {}{fed}", rows.join(" · ")) };
    }
    if let Some(name) = arg.strip_prefix("status ").map(str::trim) {
        // `/access status <rule>`: what the rule's reader shows now, without making a check.
        use engine_net::security::{RuleState, rule_state};
        let Some(rule) = table.find(name) else { return format!("Unknown Access Rule: {name}") };
        let streak = world.access_log.refused_streak(&rule.label);
        return match rule_state(rule, &world.access_log) {
            RuleState::Alarm => format!("{}: Alarm Raised · Refused: {streak}", rule.label),
            RuleState::Locked => format!("{}: Locked · Refused: {streak}", rule.label),
            RuleState::Ready => format!("{}: Ready · Refused: {streak}", rule.label),
        };
    }
    if let Some(text) = arg.strip_prefix("replay ").map(str::trim) {
        // `/access replay <counters>`: runs frame counters, in order, through the replay
        // window of assets/security.ron; a repeat or a counter below the floor is dropped.
        let mut window = engine_net::security::ReplayWindow::new(table.replay_window);
        let (mut accepted, mut dropped) = (0u32, 0u32);
        for part in text.split_whitespace().take(32) {
            let Ok(counter) = part.parse::<u64>() else { return format!("Unknown Access Counter: {part}") };
            if window.accept(counter) { accepted += 1 } else { dropped += 1 }
        }
        return format!("Access Replay: Window {} · Accepted: {accepted} · Dropped: {dropped} · Floor: {}",
            window.width(), window.floor());
    }
    if let Some(text) = arg.strip_prefix("hello ").map(str::trim) {
        // `/access hello <world> [as <role>] [at <world>] [tamper]`: signs a handshake hello
        // for that world number with the install's key (a one-off key when none can be
        // read), then verifies it: `as` changes the role after signing, `at` verifies
        // against another world and `tamper` flips one signed bit. Only the first passes.
        use engine_net::security::{sign_hello, verify_hello};
        let mut parts = text.split_whitespace().take(8);
        let Some(signed_world) = parts.next().and_then(|p| p.parse::<u64>().ok()) else {
            return "Unknown Access World".to_owned();
        };
        let secret = crate::multiplayer::gameplay::player_key().map(|key| key.to_bytes())
            .or_else(|_| engine_net::identity::random_bytes());
        let (Ok(secret), Ok(session)) = (secret, engine_net::identity::random_bytes()) else {
            return "Access Hello: Unavailable".to_owned();
        };
        let mut hello = sign_hello(&secret, session, signed_world, own_role);
        let mut checked_world = signed_world;
        while let Some(part) = parts.next() {
            if part.eq_ignore_ascii_case("tamper") {
                hello.session[0] ^= 1;
            } else if part.eq_ignore_ascii_case("as") {
                let Some(role) = parts.next().and_then(Role::parse) else { return "Unknown Access Role".to_owned() };
                hello.role = role;
            } else if part.eq_ignore_ascii_case("at") {
                let Some(other) = parts.next().and_then(|p| p.parse::<u64>().ok()) else {
                    return "Unknown Access World".to_owned();
                };
                checked_world = other;
            } else {
                return format!("Unknown Access Option: {part}");
            }
        }
        return format!("Access Hello: {} · {}", hello.role.label(),
            if verify_hello(&hello, checked_world) { "Verified" } else { "Refused" });
    }
    if let Some(text) = arg.strip_prefix("admit ").map(str::trim) {
        // `/access admit <world> [as <role>] [at <world>] [tamper]`: signs a hello claiming
        // a role (the current one unless `as` names another) with the install's key, then
        // runs the host check: the signature must hold and the world's roster must grant
        // that key at least the claimed role (/access grant <key> <role>; no grant is Guest).
        use engine_net::security::{HelloOutcome, admit_hello, sign_hello};
        let mut parts = text.split_whitespace().take(8);
        let Some(signed_world) = parts.next().and_then(|p| p.parse::<u64>().ok()) else {
            return "Unknown Access World".to_owned();
        };
        let (mut claimed, mut checked_world, mut tamper) = (own_role, signed_world, false);
        while let Some(part) = parts.next() {
            if part.eq_ignore_ascii_case("tamper") {
                tamper = true;
            } else if part.eq_ignore_ascii_case("as") {
                let Some(role) = parts.next().and_then(Role::parse) else { return "Unknown Access Role".to_owned() };
                claimed = role;
            } else if part.eq_ignore_ascii_case("at") {
                let Some(other) = parts.next().and_then(|p| p.parse::<u64>().ok()) else {
                    return "Unknown Access World".to_owned();
                };
                checked_world = other;
            } else {
                return format!("Unknown Access Option: {part}");
            }
        }
        let secret = crate::multiplayer::gameplay::player_key().map(|key| key.to_bytes())
            .or_else(|_| engine_net::identity::random_bytes());
        let (Ok(secret), Ok(session)) = (secret, engine_net::identity::random_bytes()) else {
            return "Access Admit: Unavailable".to_owned();
        };
        let mut hello = sign_hello(&secret, session, signed_world, claimed);
        if tamper { hello.session[0] ^= 1; }
        return match admit_hello(&hello, checked_world, &world.access_roster) {
            HelloOutcome::Admitted(role) => format!("Access Admit: {}", role.label()),
            HelloOutcome::BadSignature => "Access Admit: Refused · Signature".to_owned(),
            HelloOutcome::RoleNotGranted { claimed, granted } =>
                format!("Access Admit: Refused · Claimed: {} · Granted: {}", claimed.label(), granted.label()),
        };
    }
    if arg.eq_ignore_ascii_case("handshake") {
        return format!("Access Handshake: Limit {}", engine_net::security::HandshakeTimer::new(table.handshake_ticks).limit());
    }
    if let Some(text) = arg.strip_prefix("handshake ").map(str::trim) {
        // `/access handshake <steps> [done <steps>]`: runs the handshake limit of
        // assets/security.ron for that many fixed steps; `done` finishes it, then steps on.
        use engine_net::security::{HandshakeState, HandshakeTimer};
        let mut timer = HandshakeTimer::new(table.handshake_ticks);
        let mut parts = text.split_whitespace().take(8);
        while let Some(part) = parts.next() {
            if part.eq_ignore_ascii_case("done") {
                timer.complete();
                continue;
            }
            let Ok(steps) = part.parse::<u32>() else { return format!("Unknown Access Steps: {part}") };
            timer.advance(steps);
        }
        return match timer.state() {
            HandshakeState::Waiting => format!("Access Handshake: Limit {} · Waiting · Left: {}", timer.limit(), timer.remaining()),
            HandshakeState::Complete => format!("Access Handshake: Limit {} · Complete", timer.limit()),
            HandshakeState::Abandoned => format!("Access Handshake: Limit {} · Abandoned", timer.limit()),
        };
    }
    if arg.eq_ignore_ascii_case("log") {
        let log = &world.access_log;
        return match log.last() {
            Some(e) => format!("Access Log: {} · Last: {} · {} · {}", log.total(), e.rule, e.role.label(),
                if e.admitted { "Admitted" } else { "Refused" }),
            None => "Access Log: 0".to_owned(),
        };
    }
    if let Some(sub) = arg.strip_prefix("log ").map(str::trim) {
        let log = &mut world.access_log;
        if sub.eq_ignore_ascii_case("recent") {
            // `/access log recent`: the newest five checks, newest first.
            let rows: Vec<String> = log.recent(5).map(|e| format!("{} {} {}", e.rule, e.role.label(),
                if e.admitted { "Admitted" } else { "Refused" })).collect();
            return if rows.is_empty() { "Access Log: 0".to_owned() }
                else { format!("Access Log: {} · {}", log.total(), rows.join(" · ")) };
        }
        if sub.eq_ignore_ascii_case("refused") {
            // `/access log refused`: how many held checks were refused, and the newest five.
            let rows: Vec<String> = log.refused(5).map(|e| format!("{} {}", e.rule, e.role.label())).collect();
            return if rows.is_empty() { "Access Log Refused: 0".to_owned() }
                else { format!("Access Log Refused: {} · {}", log.refused_count(), rows.join(" · ")) };
        }
        if sub.eq_ignore_ascii_case("clear") {
            // `/access log clear`: emptying the log needs Admin or Owner.
            if !matches!(own_role, Role::Owner | Role::Admin) {
                return format!("Access Log Clear: Refused · Role: {}", own_role.label());
            }
            log.clear();
            return "Access Log: 0".to_owned();
        }
        if let Some(rule) = table.find(sub) {
            // `/access log <rule>`: held checks of one rule, split by outcome.
            let (admitted, refused) = log.rule_counts(&rule.label);
            return format!("Access Log: {} · Admitted: {admitted} · Refused: {refused}", rule.label);
        }
        return format!("Unknown Access Log Option: {sub}");
    }
    // `/access <rule> [role] code <digits>`: the keypad code entered with the check.
    let (arg, entered) = match arg.rsplit_once(" code ") {
        Some((head, code)) => (head.trim(), Some(code.trim())),
        None => (arg, None),
    };
    // `/access <rule> key <64 hex digit key>`: a reader check; the role is the one the
    // roster grants that key, and a key with no grant is a Guest.
    let (name, role) = if let Some((head, key)) = arg.rsplit_once(" key ") {
        let Some(peer) = engine_net::security::parse_peer(key.trim()) else {
            return "Unknown Access Key".to_owned();
        };
        (head.trim(), world.access_roster.role_of_presented(&peer))
    } else {
        match arg.rsplit_once(' ').and_then(|(n, r)| Some((n.trim(), Role::parse(r)?))) {
            Some(split) => split,
            None => (arg, own_role),
        }
    };
    let Some(rule) = table.find(name) else { return format!("Unknown Access Rule: {name}") };
    // A rule with a lockout stops checking after that many refusals in a row; the
    // locked reply is not logged, so only an Admin or Owner check or a cleared log releases it.
    if engine_net::security::locked_out(rule, role, &world.access_log) {
        return format!("{}: Locked · Refused: {}", rule.label, world.access_log.refused_streak(&rule.label));
    }
    let held: Vec<&str> = rule.needs_key_item.iter().map(String::as_str)
        .filter(|key| world_commands::resolve_item(key).is_some_and(|item| world.inventory.count_item(item) > 0))
        .collect();
    let decision = decide_with_code(rule, role, &held, entered);
    if rule.log {
        world.access_log.record(&rule.label, role, decision == Decision::Admitted);
    }
    let reply = match decision {
        Decision::Admitted => return format!("{}: Admitted · {}", rule.label, role.label()),
        Decision::RoleTooLow { needs } => format!("{}: Refused · Requires: {}", rule.label, needs.label()),
        Decision::MissingKey { item } => format!("{}: Refused · Requires: {item}", rule.label),
        Decision::WrongCode => format!("{}: Refused · Requires: Code", rule.label),
    };
    // A refusal that reaches the rule's alarm count says so; rules without an alarm reply as before.
    if engine_net::security::alarm_raised(rule, &world.access_log) { format!("{reply} · Alarm Raised") } else { reply }
}

pub(crate) fn command(line: &str, world: &mut World, player: &mut Player, clock: &mut DayNightCycle) -> (UiAction, Vec<String>) {
    if line == "/realm" || line.starts_with("/realm ") {
        let feet = player.pos * world.voxel_scale.meters();
        let reply = crate::world::travel::civilization::politics::command(world, feet, &line[6..]);
        return (UiAction::None, vec![reply]);
    }
    if line == "/portal" || line.starts_with("/portal ") {
        let reply = crate::world::portal_summon::command(world, player, line[7..].trim());
        return (UiAction::None, vec![reply]);
    }
    if line == "/mill" || line.starts_with("/mill ") {
        let reply = crate::world::mill::command(world, player, line[5..].trim());
        return (UiAction::None, vec![reply]);
    }
    if line == "/warp" || line.starts_with("/warp ") {
        let reply = crate::world::factory::transmission::warp_command(world, player, line[5..].trim());
        return (UiAction::None, vec![reply]);
    }
    if line == "/ledger" {
        world.item_ledger.enable_from_env();
        let reply = match world.item_ledger.summary() {
            Some((n, ok)) => format!("Item ledger: {n} entries, chain {}", if ok { "intact" } else { "broken" }),
            None => "Item ledger: off".to_string(),
        };
        return (UiAction::None, vec![reply]);
    }
    if line == "/emote" || line.starts_with("/emote ") {
        return (UiAction::None, vec![emote(line[6..].trim())]);
    }
    if line == "/script" || line.starts_with("/script ") {
        return (UiAction::None, vec![script(world, player, line[7..].trim())]);
    }
    if line == "/access" || line.starts_with("/access ") {
        return (UiAction::None, vec![access(world, line[7..].trim())]);
    }
    let parsed = match commands::parse(line) {
        Ok(command) => command,
        Err(reason) => return (UiAction::None, vec![reason]),
    };
    match parsed {
        Command::Help => return (UiAction::None, vec![HELP.to_owned(), format!("{} (Creative)", crate::world::portal_summon::USAGE)]),
        Command::List => return (UiAction::None, vec!["Players: You (local owner)".to_owned()]),
        Command::Msg { .. } | Command::Name(_) | Command::GamemodeOf { .. } | Command::Kick { .. } | Command::Tp { .. } | Command::Op { .. }
        | Command::Deop { .. } | Command::Whitelist { .. } | Command::Ban { .. } | Command::Pardon { .. }
        | Command::Banlist | Command::Stop => return (UiAction::None, vec!["Hosted sessions only".to_owned()]),
        _ => {}
    }
    let view = Solo { mode: world.rules.mode, time: clock.time_of_day(), seed: u64::from(world.sample_config().seed) };
    let outcome = commands::execute(SOLO, &parsed, &view);
    let mut replies = outcome.private;
    let mut action = UiAction::None;
    // The crate words broadcasts for other players; a lone player reads the local state line instead.
    let mut broadcast = outcome.broadcast;
    for effect in outcome.effects {
        match effect {
            Effect::Gamemode { mode, .. } => {
                broadcast.clear();
                let mut rules = world.rules;
                rules.mode = match mode {
                    commands::GameMode::Survival => GameMode::Survival,
                    commands::GameMode::Creative => GameMode::Creative,
                    commands::GameMode::Adventure => GameMode::Adventure,
                    commands::GameMode::Spectator => GameMode::Spectator,
                };
                world.set_rules(rules);
                replies.push(format!("Game mode: {}", rules.mode.label()));
            }
            Effect::SetTime(time) => {
                let eye = player.pos.as_dvec3() * f64::from(world.voxel_scale.meters());
                crate::planet::set_local_time(world.world_type, eye, clock, time);
            }
            Effect::Save => action = UiAction::SaveWorld,
            Effect::World { change, .. } => {
                let creative = world.rules.mode.creative_tools();
                let body = world_commands::Body { player: &mut *player, creative };
                match world_commands::apply(&change, world, Some(body), clock) {
                    Ok(text) | Err(text) => replies.push(text),
                }
            }
            // Access, rename and player teleports are refused above.
            Effect::Kick { .. } | Effect::Teleport { .. } | Effect::SetOp { .. } | Effect::Rename { .. }
            | Effect::Whitelist { .. } | Effect::SetWhitelist(_) | Effect::Ban { .. } | Effect::Pardon { .. }
            | Effect::Stop => {}
        }
    }
    replies.extend(broadcast);
    (action, replies)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::{WorldType, adventure, inventory::Item, rules::Rules};
    use world_commands::resolve_item;

    fn run(line: &str, world: &mut World, player: &mut Player, clock: &mut DayNightCycle) -> (UiAction, Vec<String>) {
        command(line, world, player, clock)
    }

    #[test]
    fn items_resolve_by_display_name_or_snake_case() {
        assert_eq!(resolve_item("steel_sword"), Some(Item::Weapon(2)));
        assert_eq!(resolve_item("STEEL SWORD"), Some(Item::Weapon(2)));
        assert!(matches!(resolve_item("stone"), Some(Item::Block(_))));
        assert_eq!(resolve_item("no_such_thing"), None);
    }

    #[test]
    fn creatures_resolve_from_the_bestiary() {
        assert_eq!(adventure::species_named("ruin_skitterer").map(|(k, _)| k), Some(0));
        assert_eq!(adventure::species_named("Ruin Skitterer").map(|(_, n)| n), Some("Ruin Skitterer"));
        assert!(adventure::species_named("dragon").is_none());
    }

    #[test]
    fn world_commands_change_mode_time_weather_and_border() {
        let mut world = World::new(WorldType::Superflat, engine_core::VoxelScalePreset::OneMeter);
        let mut player = Player::new();
        player.pos = world.suggested_spawn();
        let mut clock = DayNightCycle::default();

        run("/gamemode spectator", &mut world, &mut player, &mut clock);
        assert_eq!(world.rules.mode, GameMode::Spectator);
        let (_, replies) = run("/gamemode hardcore", &mut world, &mut player, &mut clock);
        assert!(replies[0].contains("gamemode takes"), "{replies:?}");

        run("/time set midnight", &mut world, &mut player, &mut clock);
        assert!((clock.time_of_day() - 0.0).abs() < 1e-4 || (clock.time_of_day() - 1.0).abs() < 1e-4);
        run("/time set 6000", &mut world, &mut player, &mut clock);
        assert!((clock.time_of_day() - 0.5).abs() < 1e-4, "ticks count from sunrise");

        run("/weather thunder", &mut world, &mut player, &mut clock);
        assert!(clock.cloud_controls().cumulonimbus >= crate::simulation::storms::THUNDER_CUMULONIMBUS);
        run("/weather rain", &mut world, &mut player, &mut clock);
        let rain = clock.cloud_controls().cumulonimbus;
        assert!(rain < crate::simulation::storms::THUNDER_CUMULONIMBUS && crate::simulation::storms::precipitation(rain) > 0.3);
        run("/weather clear", &mut world, &mut player, &mut clock);
        assert_eq!(clock.cloud_controls().cumulonimbus, 0.0);

        run("/worldborder 200", &mut world, &mut player, &mut clock);
        assert_eq!(world.rules.border_m, 200);
        assert_eq!(Rules::decode(&world.rules.encode()).unwrap().border_m, 0);
        run("/worldborder off", &mut world, &mut player, &mut clock);
        assert_eq!(world.rules.border_m, 0);
        run("/worldborder 3", &mut world, &mut player, &mut clock);
        assert_eq!(world.rules.border_m, 0);

        run("/gamerule pvp true", &mut world, &mut player, &mut clock);
        assert!(world.rules.pvp);
        let (_, replies) = run("/kick Bo", &mut world, &mut player, &mut clock);
        assert_eq!(replies, vec!["Hosted sessions only"]);
    }

    #[test]
    fn give_lands_in_the_pack_and_summon_reaches_the_world() {
        let mut world = World::new(WorldType::Superflat, engine_core::VoxelScalePreset::OneMeter);
        let mut player = Player::new();
        player.pos = world.suggested_spawn();
        let mut clock = DayNightCycle::default();
        world.rules.mode = GameMode::Survival;
        let (_, replies) = run("/give stone 5", &mut world, &mut player, &mut clock);
        assert_eq!(replies, vec!["Use /gamemode creative before /give"]);

        world.rules.mode = GameMode::Creative;
        let stone = resolve_item("stone").unwrap();
        let before = world.inventory.count_item(stone);
        let (action, replies) = run("/give stone 70", &mut world, &mut player, &mut clock);
        assert!(matches!(action, UiAction::None));
        assert_eq!(world.inventory.count_item(stone), before + 70, "{replies:?}: more than one stack arrives");
        let (_, replies) = run("/give copper_sword 0", &mut world, &mut player, &mut clock);
        assert!(replies[0].starts_with("count is"), "{replies:?}");

        let before = world.adventure.enemies.len();
        run("/summon ruin_skitterer", &mut world, &mut player, &mut clock);
        assert_eq!(world.adventure.enemies.len(), before + 1);
        let (_, replies) = run("/summon dragon", &mut world, &mut player, &mut clock);
        assert_eq!(replies, vec!["Unknown creature"]);
    }
}
