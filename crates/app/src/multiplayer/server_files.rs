//! Server files kept beside the world: settings and access lists.
//!
//! Both are plain text so an operator can edit them by hand. A missing file means
//! defaults, and an unreadable one is reported rather than fatal: a broken file
//! must not stop the host from starting.

use engine_net::admin::{AccessList, ServerSettings};
use std::path::Path;

pub const SETTINGS_FILE: &str = "server.properties";
pub const ACCESS_FILE: &str = "server.access";

pub struct Loaded {
    pub settings: ServerSettings,
    pub access: AccessList,
    pub warnings: Vec<String>,
}

/// Reads both files, falling back to defaults and collecting anything ignored.
pub fn load(dir: &Path) -> Loaded {
    let mut warnings = Vec::new();
    let settings = match std::fs::read_to_string(dir.join(SETTINGS_FILE)) {
        Ok(text) => {
            let (settings, problems) = ServerSettings::parse(&text);
            warnings.extend(problems.into_iter().map(|p| format!("{SETTINGS_FILE}: {p}")));
            settings
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => ServerSettings::default(),
        Err(error) => {
            warnings.push(format!("{SETTINGS_FILE}: {error}"));
            ServerSettings::default()
        }
    };
    let access = match std::fs::read_to_string(dir.join(ACCESS_FILE)) {
        Ok(text) => {
            let (access, problems) = AccessList::parse(&text);
            warnings.extend(problems.into_iter().map(|p| format!("{ACCESS_FILE}: {p}")));
            access
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => AccessList::default(),
        Err(error) => {
            warnings.push(format!("{ACCESS_FILE}: {error}"));
            AccessList::default()
        }
    };
    Loaded { settings, access, warnings }
}

/// Writes both files, creating the directory if needed.
pub fn save(dir: &Path, settings: &ServerSettings, access: &AccessList) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    crate::world::storage::atomic_write(&dir.join(SETTINGS_FILE), settings.to_text().as_bytes())?;
    crate::world::storage::atomic_write(&dir.join(ACCESS_FILE), access.to_text().as_bytes())?;
    Ok(())
}

/// Dev probe: saves a marked settings/access pair into a scratch directory, reloads
/// it, and reports what is on disk. Touches no live save files.
pub(crate) fn observe_round_trip(max_players: usize, pvp: bool) -> serde_json::Value {
    let dir = std::env::temp_dir().join("voxel-server-files-probe");
    let _ = std::fs::remove_dir_all(&dir);
    let mut settings = ServerSettings::default();
    settings.max_players = max_players.clamp(1, 1000);
    settings.pvp = pvp;
    let mut access = AccessList::default();
    let _ = access.ban("ProbeName", "probe");
    let saved = save(&dir, &settings, &access);
    let loaded = load(&dir);
    let size = |name: &str| std::fs::metadata(dir.join(name)).map(|m| m.len()).unwrap_or(0);
    let stray = std::fs::read_dir(&dir)
        .map(|rd| rd.flatten().filter(|e| e.file_name() != SETTINGS_FILE && e.file_name() != ACCESS_FILE).count())
        .unwrap_or(0);
    let out = serde_json::json!({
        "saved_ok": saved.is_ok(),
        "error": saved.err().map(|e| e.to_string()),
        "settings_present": dir.join(SETTINGS_FILE).is_file(),
        "access_present": dir.join(ACCESS_FILE).is_file(),
        "settings_bytes": size(SETTINGS_FILE),
        "access_bytes": size(ACCESS_FILE),
        "stray_files": stray,
        "round_trip_equal": loaded.settings == settings,
        "max_players": loaded.settings.max_players,
        "pvp": loaded.settings.pvp,
        "banned": loaded.access.ban_reason("probename") == Some("probe"),
        "warnings": loaded.warnings.len(),
    });
    let _ = std::fs::remove_dir_all(&dir);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_directory_yields_defaults() {
        let dir = std::env::temp_dir().join("voxel-server-files-missing");
        let _ = std::fs::remove_dir_all(&dir);
        let loaded = load(&dir);
        assert_eq!(loaded.settings, ServerSettings::default());
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    }

    #[test]
    fn both_files_survive_a_round_trip() {
        let dir = std::env::temp_dir().join("voxel-server-files-round");
        let _ = std::fs::remove_dir_all(&dir);
        let mut settings = ServerSettings::default();
        settings.motd = "quiet valley".to_owned();
        settings.whitelist = true;
        let mut access = AccessList::default();
        access.set_op("Ana", true).expect("op");
        access.ban("Bo", "grief").expect("ban");
        save(&dir, &settings, &access).expect("save");

        let loaded = load(&dir);
        assert_eq!(loaded.settings, settings);
        assert!(loaded.access.is_op("ana"));
        assert_eq!(loaded.access.ban_reason("BO"), Some("grief"));
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
