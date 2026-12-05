//! Standalone region snapshot: a fixed cuboid of voxels plus machine blobs,
//! owner and budget nesting. Pure; no world, wall-clock or I/O.
#![allow(dead_code)]

/// Budget node; a child's limit may not exceed the parent's remaining limit.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct BudgetNode {
    pub id: u32,
    pub limit: u32,
    pub children: Vec<u32>,
}

impl BudgetNode {
    /// Re-parent `child` under `self`; `used` is the sum of existing child limits.
    pub fn adopt(&mut self, child: &BudgetNode, used: u32) -> Result<(), &'static str> {
        if child.limit > self.limit.saturating_sub(used) {
            return Err("budget exceeds parent");
        }
        self.children.push(child.id);
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct RegionBlob {
    pub version: u16,
    pub size: [u8; 3],
    /// Palette indices in x,y,z order.
    pub voxels: Vec<u16>,
    pub palette: Vec<String>,
    /// Machine programs etc. keyed by position relative to origin, sorted.
    pub block_entities: Vec<([u8; 3], Vec<u8>)>,
    pub owner: Option<u32>,
    pub budget: BudgetNode,
    pub parent_anchor: [i32; 3],
}

/// Copy a cuboid; `name_at` returns the voxel name at a relative position.
pub fn capture(
    size: [u8; 3],
    name_at: impl Fn([u8; 3]) -> String,
    mut block_entity: impl FnMut([u8; 3]) -> Option<Vec<u8>>,
) -> RegionBlob {
    let mut blob = RegionBlob { version: 1, size, ..Default::default() };
    for x in 0..size[0] {
        for y in 0..size[1] {
            for z in 0..size[2] {
                let name = name_at([x, y, z]);
                let idx = match blob.palette.iter().position(|p| *p == name) {
                    Some(i) => i,
                    None => {
                        blob.palette.push(name);
                        blob.palette.len() - 1
                    }
                };
                blob.voxels.push(idx as u16);
                if let Some(data) = block_entity([x, y, z]) {
                    blob.block_entities.push(([x, y, z], data));
                }
            }
        }
    }
    blob
}

/// Validate then write; nothing is written when the budget check fails.
pub fn paste(
    blob: &RegionBlob,
    parent: &mut BudgetNode,
    used: u32,
    mut set: impl FnMut([u8; 3], &str),
    mut set_entity: impl FnMut([u8; 3], &[u8]),
) -> Result<(), &'static str> {
    let [sx, sy, sz] = blob.size;
    if blob.voxels.len() != sx as usize * sy as usize * sz as usize {
        return Err("size mismatch");
    }
    if blob.voxels.iter().any(|&i| i as usize >= blob.palette.len()) {
        return Err("bad palette index");
    }
    parent.adopt(&blob.budget, used)?;
    let mut i = 0;
    for x in 0..sx {
        for y in 0..sy {
            for z in 0..sz {
                set([x, y, z], &blob.palette[blob.voxels[i] as usize]);
                i += 1;
            }
        }
    }
    for (p, d) in &blob.block_entities {
        set_entity(*p, d);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_budget() {
        let blob = capture([2, 2, 2], |p| if p == [1, 0, 1] { "chest".into() } else { "air".into() },
            |p| (p == [1, 0, 1]).then(|| vec![7]));
        let mut out = std::collections::HashMap::new();
        let mut parent = BudgetNode { id: 1, limit: 10, children: vec![] };
        let mut b = blob.clone();
        b.budget = BudgetNode { id: 2, limit: 5, children: vec![] };
        assert!(paste(&b, &mut parent, 0, |p, n| { out.insert(p, n.to_string()); }, |_, _| {}).is_ok());
        assert_eq!(out[&[1, 0, 1]], "chest");
        assert!(paste(&b, &mut parent, 8, |_, _| {}, |_, _| {}).is_err());
    }
}
