//! World systems: whole gameplay pillars (machines, magic, space...) that a
//! world can leave out. The catalogue is `assets/systems.ron`; a world keeps
//! the ids it switched off in a text sidecar, so a world made before a system
//! existed plays with it on, exactly as it always did. No save version change.
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

pub const FILE: &str = "systems.ron";
const CATALOG_RON: &str = include_str!("../../../../assets/systems.ron");

/// One catalogue row; see the header of `assets/systems.ron`.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Def {
    pub bit: u8,
    pub id: String,
    pub label: String,
    pub hint: String,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub tabs: Vec<u32>,
    #[serde(default)]
    pub parity: Vec<String>,
    /// False keeps the bit reserved but hides the switch on the new-world screen.
    #[serde(default = "offered_default")]
    pub offered: bool,
    /// True: the system is off unless the world's sidecar lists it under `on`.
    #[serde(default)]
    pub default_off: bool,
    /// Optional per-tick work cap a quota system reads (e.g. drained cells per step).
    #[serde(default)]
    pub max_cells_per_tick: Option<u32>,
}

fn offered_default() -> bool {
    true
}

/// Every system, in catalogue order. A broken table logs once and leaves
/// every system on, which is how the game played before switches existed.
pub fn catalog() -> &'static [Def] {
    static CATALOG: OnceLock<Vec<Def>> = OnceLock::new();
    CATALOG.get_or_init(|| match ron::from_str::<Vec<Def>>(CATALOG_RON) {
        Ok(rows) if rows.iter().all(|d| d.bit < 128) => rows,
        Ok(_) => {
            eprintln!("[systems] assets/systems.ron: bit must be below 128");
            Vec::new()
        }
        Err(e) => {
            eprintln!("[systems] assets/systems.ron: {e}");
            Vec::new()
        }
    })
}

pub fn def(id: &str) -> Option<&'static Def> {
    catalog().iter().find(|d| d.id == id)
}

/// GAME_DESIGN §6.3 discipline rule. `MagicOnly` is the machines switch off:
/// the factory and power ticks are skipped and chip actions are refused.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Discipline {
    #[default]
    Both,
    ScienceOnly,
    MagicOnly,
}

impl Discipline {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "both" => Some(Self::Both),
            "science_only" => Some(Self::ScienceOnly),
            "magic_only" => Some(Self::MagicOnly),
            _ => None,
        }
    }

    /// GAME_DESIGN §6.3: the furthest band this discipline declares in
    /// `assets/progression.ron`. `None` for `Both` or an unknown band name.
    pub fn declared_reach(self) -> Option<&'static str> {
        const BANDS: [&str; 6] = ["Survival", "Workshop", "Mechanized", "Industrial", "Combined", "Planetary"];
        let reach = &crate::world::progression::table::TABLE.discipline_reach;
        let name = match self {
            Self::Both => return None,
            Self::ScienceOnly => reach.science_only.as_str(),
            Self::MagicOnly => reach.magic_only.as_str(),
        };
        BANDS.iter().copied().find(|band| band.eq_ignore_ascii_case(name.trim()))
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Both => "both",
            Self::ScienceOnly => "science_only",
            Self::MagicOnly => "magic_only",
        }
    }
}

/// The systems one world plays with, as a mask of the ones switched off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Systems {
    off: u128,
}

impl Default for Systems {
    fn default() -> Self {
        Self { off: default_off_mask() }
    }
}

fn default_off_mask() -> u128 {
    catalog().iter().filter(|d| d.default_off).fold(0u128, |m, d| m | 1u128 << d.bit)
}

#[derive(Default, Deserialize, Serialize)]
struct Sidecar {
    off: Vec<String>,
    #[serde(default)]
    on: Vec<String>,
}

impl Systems {
    /// Unknown ids are on: code may ask about a system before its row exists.
    pub fn enabled(self, id: &str) -> bool {
        def(id).is_none_or(|d| self.off & (1u128 << d.bit) == 0)
    }

    /// Hive production (A11-04); off unless a world lists it under `on`.
    pub fn bees(self) -> bool {
        self.enabled("bees")
    }

    pub fn automation(self) -> bool {
        self.enabled("automation")
    }

    pub fn magic(self) -> bool {
        self.enabled("magic")
    }

    /// The world's discipline rule, read from the existing switches so no
    /// save or sidecar field is added: magic off is science-only, machines
    /// off is magic-only, anything else (every existing world) is both.
    pub fn discipline(self) -> Discipline {
        match (self.magic(), self.automation()) {
            (false, _) => Discipline::ScienceOnly,
            (true, false) => Discipline::MagicOnly,
            (true, true) => Discipline::Both,
        }
    }

    /// Applies a discipline by switching magic and machines; the switches'
    /// own requirement rules carry the rest along.
    pub fn set_discipline(&mut self, discipline: Discipline) {
        let (magic, automation) = match discipline {
            Discipline::Both => (true, true),
            Discipline::ScienceOnly => (false, true),
            Discipline::MagicOnly => (true, false),
        };
        self.set("magic", magic);
        self.set("automation", automation);
    }

    /// Switches one system, carrying its requirements along: switching on
    /// also switches on what it requires; switching off also switches off
    /// everything that requires it. Returns false for an unknown id.
    pub fn set(&mut self, id: &str, on: bool) -> bool {
        let Some(d) = def(id) else { return false };
        if on {
            self.off &= !(1u128 << d.bit);
            for need in &d.requires {
                if !self.enabled(need) {
                    self.set(need, true);
                }
            }
        } else {
            self.off |= 1u128 << d.bit;
            for other in catalog() {
                if other.requires.iter().any(|r| r == id) && self.enabled(&other.id) {
                    self.set(&other.id, false);
                }
            }
        }
        true
    }

    /// False when a switched-off system owns inventory page `page`.
    pub fn tab_visible(self, page: u32) -> bool {
        catalog().iter().all(|d| self.enabled(&d.id) || !d.tabs.contains(&page))
    }

    /// Ids switched off, in catalogue order.
    pub fn off_ids(self) -> Vec<&'static str> {
        catalog().iter().filter(|d| !self.enabled(&d.id)).map(|d| d.id.as_str()).collect()
    }

    /// The systems in `world_dir`. A missing file means every system is on;
    /// ids the catalogue no longer has are ignored with a log line.
    pub fn load(world_dir: &Path) -> Result<Self> {
        let path = world_dir.join(FILE);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e).with_context(|| format!("Cannot read {}", path.display())),
        };
        let file: Sidecar = ron::from_str(&text).with_context(|| path.display().to_string())?;
        let mut systems = Self::default();
        for id in &file.off {
            if !systems.set(id, false) {
                eprintln!("[systems] {}: unknown system {id:?} ignored", path.display());
            }
        }
        for id in &file.on {
            systems.set(id, true);
        }
        Ok(systems)
    }

    /// Writes the sidecar through a temporary; with every system on the
    /// file is removed so the folder looks like any older world.
    pub fn save(self, world_dir: &Path) -> Result<()> {
        let path = world_dir.join(FILE);
        if self.off == default_off_mask() {
            return match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    Err(e).with_context(|| format!("Cannot remove {}", path.display()))
                }
                _ => Ok(()),
            };
        }
        let on = catalog().iter().filter(|d| d.default_off && self.enabled(&d.id)).map(|d| d.id.clone()).collect();
        let file = Sidecar { off: self.off_ids().into_iter().map(str::to_owned).collect(), on };
        let text = ron::ser::to_string_pretty(&file, ron::ser::PrettyConfig::default())?;
        let tmp = world_dir.join(format!("{FILE}.tmp"));
        std::fs::write(&tmp, text).with_context(|| format!("Cannot write {}", tmp.display()))?;
        std::fs::rename(&tmp, &path).with_context(|| format!("Cannot publish {}", path.display()))?;
        #[cfg(unix)]
        std::fs::File::open(world_dir)?.sync_all()?;
        Ok(())
    }

    /// Makes these the systems menus show; the simulation reads the world's own.
    pub fn publish(self) {
        ACTIVE.store(self.off as u64, Ordering::Relaxed);
        ACTIVE_HI.store((self.off >> 64) as u64, Ordering::Relaxed);
        // Worldgen reads this switch directly; default off keeps terrain unchanged.
        engine_worldgen::planetary::set_tilted_dip_joints_world(self.enabled("tilted_dip_joints"));
        engine_worldgen::planetary::set_tilted_detachment_core_world(self.enabled("tilted_detachment_core"));
        engine_worldgen::planetary::set_tilted_flatiron_facets(self.enabled("tilted_flatiron_facets"));
        engine_worldgen::planetary::set_hogback_ridges(self.enabled("tilted_hogback_ridges"));
        engine_worldgen::planetary::set_tilted_boudinage_ledges(self.enabled("tilted_boudinage_ledges"));
        // Thermal step reads this switch; default off keeps melting unchanged.
        crate::simulation::heat::set_warm_substrate(self.enabled("warm_substrate_ice_melt"));
        crate::simulation::heat::set_cold_air_shed_world(self.enabled("thermal_cold_air_shedding"));
    }

    /// The systems of the open world for presentation code without a world
    /// handle. Every system shows when no world has published.
    pub fn active() -> Self {
        let hi = u128::from(ACTIVE_HI.load(Ordering::Relaxed)) << 64;
        Self { off: hi | u128::from(ACTIVE.load(Ordering::Relaxed)) }
    }
}

/// Published mask, bits 0-63 and 64-127.
static ACTIVE: AtomicU64 = AtomicU64::new(0);
static ACTIVE_HI: AtomicU64 = AtomicU64::new(0);

/// A world published a mask with at least one system off (an all-on mask reads as unpublished).
pub fn published_some_off() -> bool {
    ACTIVE.load(Ordering::Relaxed) != 0 || ACTIVE_HI.load(Ordering::Relaxed) != 0
}
