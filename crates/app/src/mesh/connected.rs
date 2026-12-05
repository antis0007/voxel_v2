//! Neighbour-aware face variants (connected textures) from
//! `assets/connected_textures.ron`. A listed block picks a procedural texture
//! family per face cell: an `edge` family where an in-plane neighbour is a
//! different block, else the cell's slot in a `span` x `span` world-aligned
//! grid. Unlisted blocks keep their material's family, so the default table
//! (empty) leaves every mesh byte-identical.

use crate::world::BlockId;
use glam::IVec3;

#[derive(serde::Deserialize)]
struct Row {
    block: BlockId,
    /// Grid size: 1 (edge only), 2, 3 or 4.
    span: u8,
    /// `span * span` texture families, row-major in the face's (u, v) axes.
    variants: Vec<u8>,
    #[serde(default)]
    edge: Option<u8>,
    /// Family where only a diagonal in-plane neighbour differs (inner corner).
    #[serde(default)]
    corner: Option<u8>,
}

const TABLE_RON: &str = include_str!("../../../../assets/connected_textures.ron");
/// Texture families are packed below 64 in the shader key.
const FAMILY_LIMIT: u8 = 64;

fn table() -> &'static [Row] {
    static TABLE: std::sync::OnceLock<Vec<Row>> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| match ron::from_str::<Vec<Row>>(TABLE_RON) {
        Ok(rows) => rows
            .into_iter()
            .filter(|row| {
                let ok = (1..=4).contains(&row.span)
                    && row.variants.len() == usize::from(row.span) * usize::from(row.span)
                    && row.variants.iter().chain(row.edge.iter()).chain(row.corner.iter()).all(|&k| k < FAMILY_LIMIT);
                if !ok {
                    eprintln!("assets/connected_textures.ron: {:?} row ignored (span 1-4, span*span variants, families < 64)", row.block);
                }
                ok
            })
            .collect(),
        Err(error) => {
            eprintln!("assets/connected_textures.ron: {error}");
            Vec::new()
        }
    })
}

/// Texture family for the face of `block` at `world_p` facing along `axis`,
/// or `None` to keep the material's own family.
pub(super) fn face_family(
    block: BlockId,
    world_p: IVec3,
    axis: usize,
    get: impl Fn(IVec3) -> BlockId,
) -> Option<u8> {
    let row = table().iter().find(|row| row.block == block)?;
    let (ua, va) = ((axis + 1) % 3, (axis + 2) % 3);
    if let Some(edge) = row.edge {
        let mut step = IVec3::ZERO;
        for a in [ua, va] {
            for d in [-1, 1] {
                step[a] = d;
                if get(world_p + step) != block {
                    return Some(edge);
                }
            }
            step[a] = 0;
        }
    }
    if let Some(corner) = row.corner {
        let mut step = IVec3::ZERO;
        for du in [-1, 1] {
            for dv in [-1, 1] {
                step[ua] = du;
                step[va] = dv;
                if get(world_p + step) != block {
                    return Some(corner);
                }
            }
        }
    }
    let n = i32::from(row.span);
    let slot = world_p[ua].rem_euclid(n) + world_p[va].rem_euclid(n) * n;
    row.variants.get(slot as usize).copied()
}
