//! Development switches: `VOXEL_*` environment variables captured once at first use.
use std::collections::HashMap;
use std::sync::OnceLock;

static SWITCHES: OnceLock<HashMap<String, String>> = OnceLock::new();

fn map() -> &'static HashMap<String, String> {
    SWITCHES.get_or_init(|| {
        std::env::vars().filter(|(k, _)| k.starts_with("VOXEL_")).collect()
    })
}

/// Session overrides set by dev ops (A/B captures): `true` reads as "1", `false` as unset.
/// Empty unless a dev op sets one, so normal runs read the env snapshot only.
static OVERRIDES: std::sync::Mutex<Vec<(String, bool)>> = std::sync::Mutex::new(Vec::new());

fn override_of(name: &str) -> Option<bool> {
    let list = OVERRIDES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    list.iter().find(|(k, _)| k == name).map(|(_, on)| *on)
}

/// Session override only (ignores the environment snapshot), for paths whose
/// launch control is a CLI flag: `capture_switch_ab` can then A/B them live.
pub fn session_override(name: &str) -> Option<bool> {
    override_of(name)
}

/// Forces a switch on or off for this session (`None` clears it). At most 16 overrides.
/// Paths that cache a switch at first use keep their cached value.
pub fn set_override(name: &str, on: Option<bool>) -> Result<(), String> {
    let mut list = OVERRIDES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    list.retain(|(k, _)| k != name);
    if let Some(on) = on {
        if list.len() >= 16 { return Err("switch overrides: at most 16".into()); }
        list.push((name.to_string(), on));
    }
    Ok(())
}

/// Current session overrides, sorted by name.
pub fn overrides() -> Vec<(String, bool)> {
    let mut list = OVERRIDES.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    list.sort();
    list
}

/// Value of a switch, or None when unset.
pub fn get(name: &str) -> Option<&'static str> {
    match override_of(name) {
        Some(true) => Some("1"),
        Some(false) => None,
        None => map().get(name).map(String::as_str),
    }
}

/// True when the switch is set to exactly `value`.
pub fn is(name: &str, value: &str) -> bool {
    get(name) == Some(value)
}

/// Read-only JSON view: `{count, switches:{name:value}}`, filtered by `names` when non-empty, capped at 64 entries.
pub fn observe(names: &[String]) -> serde_json::Value {
    let mut all: Vec<(&String, &String)> = map().iter()
        .filter(|(k, _)| names.is_empty() || names.iter().any(|n| n == *k)).collect();
    all.sort();
    let switches: serde_json::Map<String, serde_json::Value> = all.iter().take(64)
        .map(|(k, v)| ((*k).clone(), serde_json::Value::String(v.chars().take(80).collect()))).collect();
    let unset: Vec<&String> = names.iter().filter(|n| !map().contains_key(n.as_str())).take(64).collect();
    serde_json::json!({"count": all.len(), "switches": switches, "unset": unset, "truncated": all.len() > 64, "requested": names.len(), "total_set": map().len(), "any_set": !map().is_empty(), "max_value_len": map().values().map(|v| v.chars().count()).max().unwrap_or(0),
        "set_count": names.iter().filter(|n| map().contains_key(n.as_str())).count(),
        "unset_count": names.iter().filter(|n| !map().contains_key(n.as_str())).count(),
        "overrides": overrides().into_iter().map(|(k, on)| serde_json::json!({"name": k, "on": on})).collect::<Vec<_>>(),
        "lean": lean_json(), "preset": preset_json(), "bench_profile": crate::low_spec::bench_profile_json()})
}

/// Suggested preset for this machine (same inputs as the `[preset]` log header).
fn preset_json() -> serde_json::Value {
    let cores = std::thread::available_parallelism().map_or(0, |n| n.get());
    let integrated = crate::render::integrated_gpu();
    let (name, reason) = crate::low_spec::suggested(cores, integrated);
    let auto = crate::low_spec::preset_auto();
    serde_json::json!({"suggested": name, "reason": reason, "cores": cores,
        "integrated": integrated, "source": if auto { "auto" } else { "manual" },
        "applied": crate::low_spec::preset_applied(),
        "env_set": crate::low_spec::env_preset_set()})
}

/// Resolved lean render paths (variable, then low-spec preset, then default).
fn lean_json() -> serde_json::Value {
    let p = crate::low_spec::lean_paths();
    let low = crate::low_spec::lean_low() || crate::low_spec::active() || crate::low_spec::requested();
    let on =[p.terrain_prepass, p.cloud_lean_march, p.terrain_lean, p.horizon_merge, p.cave_water_fast]
        .iter().filter(|b| **b).count();
    serde_json::json!({"preset_low": low, "terrain_prepass": p.terrain_prepass,
        "cloud_lean_march": p.cloud_lean_march, "terrain_lean": p.terrain_lean,
        "horizon_merge": p.horizon_merge, "cave_water_fast": p.cave_water_fast, "on_count": on,
        "terrain_prepass_range_chunks": p.terrain_prepass_range_chunks,
        "live_terrain_prepass_range_chunks": crate::render::terrain_prepass_range_chunks(),
        "terrain_prepass_range_flag": crate::render::terrain_prepass_range_flag(),
        "prepass_range_flip": is_set("VOXEL_PREPASS_RANGE_FLIP"),
        "stale": crate::low_spec::lean_stale(),
        "live_cloud_lean_march": crate::low_spec::lean_live().cloud_lean_march,
        "live_horizon_merge": crate::low_spec::lean_live().horizon_merge,
        "live_upgraded": crate::low_spec::lean_live_upgraded(),
        "pending": crate::low_spec::lean_pending(),
        "early_auto": crate::low_spec::lean_early(),
        "tag": crate::low_spec::lean_tag().trim()})
}

/// True when the switch is set to any value.
pub fn is_set(name: &str) -> bool {
    get(name).is_some()
}
