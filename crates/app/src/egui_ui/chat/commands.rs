use crate::world::portal_summon;

const COMMON: &[&str] = &[
    "/help", "/gamemode", "/tp", "/time", "/gamerule", "/give", "/weather", "/summon",
    "/effect", "/worldborder", "/seed", "/save-all", "/list", "/me",
];
const LOCAL: &[&str] = &["/portal", "/mill", "/realm"];
const ONLINE: &[&str] = &["/msg", "/name", "/whitelist", "/kick", "/ban", "/banlist", "/pardon", "/op", "/deop", "/stop"];

pub(super) fn suggestions(draft: &str, online: bool) -> Vec<(String, &'static str)> {
    if !draft.starts_with('/') {
        return Vec::new();
    }
    let prefix_len = draft.rsplit(char::is_whitespace).next().map_or(0, str::len);
    let split = draft.len() - prefix_len;
    let (before, prefix) = draft.split_at(split);
    let prefix_lower = prefix.to_ascii_lowercase();
    let commands = COMMON.iter().chain(if online { ONLINE } else { LOCAL });
    if before.is_empty() {
        if prefix == "/" {
            return vec![("/help".into(), "List commands")];
        }
        return commands
            .filter(|word| word.starts_with(&prefix_lower) && **word != prefix_lower)
            .take(4)
            .map(|word| (String::from(*word), usage(word, online)))
            .collect();
    }
    let before_lower = before.to_ascii_lowercase();
    let words: Vec<_> = before_lower.split_whitespace().collect();
    let options: &[&str] = match words.as_slice() {
        ["/gamemode" | "/gm"] if online => &["survival", "creative"],
        ["/gamemode" | "/gm"] => &["survival", "creative", "adventure", "spectator"],
        ["/time" | "/daylight"] => &["set", "add", "query"],
        ["/time" | "/daylight", "set"] => &["day", "noon", "night", "midnight"],
        ["/weather"] => &["clear", "rain", "thunder"],
        ["/gamerule"] => &["keepInventory", "doMobSpawning", "doDaylightCycle", "pvp", "scienceOnly", "magicOnly", "workerSiteClaims", "countedDebt"],
        ["/gamerule", _] => &["true", "false"],
        ["/effect"] => &["give", "clear"],
        ["/worldborder"] => &["off"],
        ["/portal"] if !online => portal_summon::DESTINATIONS,
        ["/mill"] if !online => &["build", "status", "load", "bake", "collect"],
        ["/whitelist" | "/wl"] if online => &["list", "add", "remove", "on", "off"],
        _ => &[],
    };
    options.iter()
        .filter(|word| word.to_ascii_lowercase().starts_with(&prefix_lower)
            && !word.eq_ignore_ascii_case(prefix))
        .take(4)
        .map(|&word| (format!("{before}{word}"), usage(words[0], online)))
        .collect()
}

pub(super) fn usage(draft: &str, online: bool) -> &'static str {
    match draft.split_whitespace().next().unwrap_or_default().to_ascii_lowercase().as_str() {
        "/help" => "List commands",
        "/portal" if !online => "/portal <destination> · home creates a return gate where supported",
        "/mill" if !online => "/mill build | status | load | bake | collect",
        "/script" if !online => "/script [repeat <ticks>] set <name> = <value> · if <test> then … else … end",
        "/script" => "Solo worlds only",
        "/gm" | "/gamemode" if online => "/gamemode survival | creative [player]",
        "/gm" | "/gamemode" => "/gamemode survival | creative | adventure | spectator",
        "/time" | "/daylight" => "/time set <day, noon, night, midnight or ticks> | add <ticks> | query",
        "/tp" | "/teleport" if online => "/tp <player> or /tp [player] <x> <y> <z>",
        "/tp" | "/teleport" => "/tp <x> <y> <z> · use ~ for relative coordinates",
        "/gamerule" => "/gamerule <rule> [true or false]",
        "/give" if online => "/give [player] <item> [count]",
        "/give" => "/give <item> [count]",
        "/weather" => "/weather clear | rain | thunder",
        "/summon" => "/summon <creature>",
        "/effect" => "/effect give <name> <seconds> [level] | clear",
        "/worldborder" => "/worldborder <metres or off>",
        "/msg" | "/tell" | "/w" if online => "/msg <player> <message>",
        "/me" => "/me <action>",
        "/name" | "/nick" if online => "/name <display name>",
        _ => "",
    }
}
