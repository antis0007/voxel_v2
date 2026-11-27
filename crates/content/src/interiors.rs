//! `assets/interiors.ron`: furniture fixtures, per-room-role placement rules and
//! per-building-role room programmes for planned buildings (Anchor Studio designs).
//! Placement lives in `engine_worldgen::architecture::interior`.
use crate::BlockId;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

const SOURCE: &str = include_str!("../../../assets/interiors.ron");

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub block: BlockId,
    pub min: (f32, f32, f32),
    pub max: (f32, f32, f32),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fixture {
    pub id: String,
    /// Width along the wall, height, depth into the room, in metres.
    pub size: (f32, f32, f32),
    /// Clear floor kept in front of the fixture, in metres.
    #[serde(default)]
    pub front: f32,
    pub parts: Vec<Part>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Place {
    Wall,
    Corner,
    Centre,
    Light,
}

fn one() -> u32 {
    1
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub fixture: String,
    pub place: Place,
    #[serde(default = "one")]
    pub count: u32,
    #[serde(default)]
    pub fill: bool,
    #[serde(default)]
    pub required: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoomDef {
    pub role: String,
    /// Editor swatch, `#rrggbb`.
    pub colour: String,
    /// Top layer of the floor slab inside rooms of this role.
    #[serde(default)]
    pub floor: Option<BlockId>,
    pub rules: Vec<Rule>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Programme {
    pub role: String,
    pub needs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Interiors {
    pub fixtures: Vec<Fixture>,
    pub rooms: Vec<RoomDef>,
    pub programmes: Vec<Programme>,
    /// Building materials offered for wall, frame, base, floor, roof and glass.
    pub palette: Vec<BlockId>,
}

impl Interiors {
    pub fn fixture(&self, id: &str) -> Option<&Fixture> {
        self.fixtures.iter().find(|f| f.id == id)
    }

    pub fn room(&self, role: &str) -> Option<&RoomDef> {
        self.rooms.iter().find(|r| r.role == role)
    }

    fn check(&self) -> Result<(), String> {
        for f in &self.fixtures {
            let (w, h, d) = f.size;
            if !(w > 0.0 && h > 0.0 && d > 0.0) || f.front < 0.0 || f.parts.is_empty() {
                return Err(format!("fixture {}: size, front or parts invalid", f.id));
            }
            for p in &f.parts {
                let ok = p.min.0 < p.max.0 && p.min.1 < p.max.1 && p.min.2 < p.max.2
                    && p.min.0 >= 0.0 && p.min.1 >= 0.0 && p.min.2 >= 0.0
                    && p.max.0 <= w + 1e-4 && p.max.1 <= h + 1e-4 && p.max.2 <= d + 1e-4;
                if !ok {
                    return Err(format!("fixture {}: part {:?} lies outside its size", f.id, p.block));
                }
            }
        }
        for r in &self.rooms {
            for rule in &r.rules {
                if self.fixture(&rule.fixture).is_none() {
                    return Err(format!("room {}: unknown fixture {}", r.role, rule.fixture));
                }
            }
        }
        for p in &self.programmes {
            if let Some(n) = p.needs.iter().find(|n| self.room(n).is_none()) {
                return Err(format!("programme {}: unknown room role {n}", p.role));
            }
        }
        Ok(())
    }
}

/// The parsed and checked table. A broken table is an error, never an empty default.
pub fn table() -> Result<&'static Interiors, &'static str> {
    static TABLE: OnceLock<Result<Interiors, String>> = OnceLock::new();
    TABLE
        .get_or_init(|| {
            let t: Interiors = ron::from_str(SOURCE).map_err(|e| format!("assets/interiors.ron: {e}"))?;
            t.check()?;
            Ok(t)
        })
        .as_ref()
        .map_err(String::as_str)
}
