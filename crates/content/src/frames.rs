//! Frame block rules: which blocks may camouflage a frame and how faces split
//! between two materials. Pure; the `frames` rule gates callers.
use std::sync::LazyLock;

#[derive(serde::Deserialize, Clone, Debug)]
pub struct FaceSplit {
    pub split: String,
    pub name: String,
    /// Faces (of 6, order +x -x +y -y +z -z) that use the first material.
    pub first_faces: u8,
}

#[derive(serde::Deserialize, Clone, Debug)]
pub struct FrameRules {
    pub deny_tags: Vec<String>,
    pub faces: Vec<FaceSplit>,
}

pub static RULES: LazyLock<FrameRules> = LazyLock::new(|| {
    let r: FrameRules = ron::from_str(include_str!("../../../assets/frames.ron"))
        .unwrap_or_else(|error| panic!("assets/frames.ron: {error}"));
    assert!(!r.faces.is_empty() && r.faces.iter().all(|f| f.first_faces <= 6), "assets/frames.ron: invalid faces");
    r
});

/// A block may be a frame skin when it is solid and carries no denied tag.
pub fn can_camouflage(solid: bool, tags: &[&str]) -> bool {
    solid && !tags.iter().any(|t| RULES.deny_tags.iter().any(|d| d == t))
}

/// Material slot (0 or 1) for a face index under the named split.
pub fn face_slot(split: &str, face: usize) -> u8 {
    let first = RULES.faces.iter().find(|f| f.split == split).map_or(6, |f| f.first_faces as usize);
    u8::from(face >= first)
}
