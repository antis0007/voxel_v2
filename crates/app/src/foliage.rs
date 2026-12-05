//! Visual profiles shared by the canopy atlas and the resident foliage mesh.
use engine_content::BlockId;

pub(crate) struct Fringe {
    pub length_m: f32,
    pub width: f32,
    pub curl: f32,
}

pub(crate) struct Profile {
    pub block: BlockId,
    pub art: &'static [u8],
    pub fringe: Option<Fringe>,
}

macro_rules! art {
    ($name:literal) => {
        include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/terrain/foliage/", $name, ".png"))
    };
}

// This is also the texture array order used by foliage_species in WGSL.
pub(crate) const PROFILES: [Profile; 5] = [
    Profile {
        block: BlockId::Leaves,
        art: art!("broadleaf"),
        fringe: Some(Fringe { length_m: 0.34, width: 0.29, curl: 0.19 }),
    },
    Profile {
        block: BlockId::Bush,
        art: art!("bush"),
        fringe: Some(Fringe { length_m: 0.27, width: 0.39, curl: 0.15 }),
    },
    Profile {
        block: BlockId::PineLeaves,
        art: art!("pine"),
        fringe: Some(Fringe { length_m: 0.31, width: 0.19, curl: 0.26 }),
    },
    Profile {
        block: BlockId::GloamingLeaves,
        art: art!("gloaming"),
        fringe: Some(Fringe { length_m: 0.35, width: 0.25, curl: 0.28 }),
    },
    Profile {
        block: BlockId::PalmLeaves,
        art: art!("palm"),
        fringe: None, // The articulated frond mesh supplies its own silhouette.
    },
];

pub(crate) fn fringe(block: BlockId) -> Option<&'static Fringe> {
    if !block.is_leaf_cutout() {
        return None;
    }
    PROFILES.iter().find(|profile| profile.block == block)?.fringe.as_ref()
}

/// Matches the look-development overrides in foliage_surface.wgsl.
pub(crate) fn review_appearance() -> u32 {
    if !std::env::args().any(|arg| arg == "--benchmark") {
        return 0;
    }
    match std::env::var("VOXEL_REVIEW_FOLIAGE").as_deref() {
        Ok("healthy") => 1,
        Ok("snow") => 2,
        Ok("autumn") => 3,
        Ok("diseased") => 4,
        Ok("blighted") => 5,
        Ok("spellblight" | "spellblighted") => 6,
        _ => 0,
    }
}

pub(crate) fn season_word([autumn, winter]: [f32; 2]) -> u32 {
    let quantize = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u32;
    quantize(autumn) | (quantize(winter) << 8)
}
