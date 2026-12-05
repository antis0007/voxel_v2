//! Far landmark list from `assets/landmarks.ron` and `site_in_cell`. Pure; no clock.
use engine_content::landmarks::LandmarkDef;
use engine_content::sites::{SiteDef, capped_cells};

/// Marker position in metres (x, z of the cell centre; y unused until height sampling) and row index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Landmark {
    pub pos: [i32; 3],
    pub def_idx: u16,
}

/// Cap on drawn markers, nearest first.
pub const MAX_LANDMARKS: usize = 64;

pub fn collect_with(sites: &[SiteDef], defs: &[LandmarkDef], seed: u64, eye: [f32; 3], range_m: u32) -> Vec<Landmark> {
    let mut out = Vec::new();
    for site in sites {
        let Some(def_idx) = defs.iter().position(|d| d.site_id == site.id) else { continue };
        let cell = (site.spacing_chunks.max(1) * 16) as i32;
        let (ex, ez) = ((eye[0].floor() as i32).div_euclid(cell), (eye[2].floor() as i32).div_euclid(cell));
        let n = (range_m as i32 / cell) + 1;
        // World-stable cap: the first `max_per_world` accepted cells, not the nearest ones.
        for (cx, cz) in capped_cells(site, seed, 128) {
            if (cx - ex).abs() > n || (cz - ez).abs() > n { continue; }
            out.push(Landmark { pos: [cx * cell + cell / 2, 0, cz * cell + cell / 2], def_idx: def_idx as u16 });
        }
    }
    let d2 = |l: &Landmark| {
        let (dx, dz) = (l.pos[0] as f32 - eye[0], l.pos[2] as f32 - eye[2]);
        dx * dx + dz * dz
    };
    out.sort_by(|a, b| d2(a).total_cmp(&d2(b)).then(a.pos.cmp(&b.pos)));
    out.truncate(MAX_LANDMARKS);
    out
}

/// Landmarks for the loaded tables.
pub fn collect(seed: u64, eye: [f32; 3], range_m: u32) -> Vec<Landmark> {
    collect_with(engine_content::sites::sites(), engine_content::landmarks::landmarks(), seed, eye, range_m)
}
