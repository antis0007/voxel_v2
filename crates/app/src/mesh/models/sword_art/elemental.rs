//! Distinct conductive-glass and living-thorn blades, sharing the voxel painter.
use super::*;

pub(super) fn body(tier: u8) -> Vec<Option<Cell>> {
    let storm = tier == 7;
    let palette = if storm { Palette {
        edge: [223, 255, 255], light: [117, 217, 234], mid: [44, 111, 142],
        dark: [20, 51, 79], core: [27, 61, 97], guard: [239, 168, 89],
        guard_dark: [126, 68, 39], wrap: [46, 66, 81], wrap_dark: [26, 32, 47],
    }} else { Palette {
        edge: [194, 228, 112], light: [114, 151, 64], mid: [59, 91, 43],
        dark: [31, 49, 28], core: [119, 52, 92], guard: [146, 105, 62],
        guard_dark: [65, 46, 32], wrap: [102, 125, 55], wrap_dark: [47, 64, 29],
    }};
    let mut grid = paint_design(&Design { tip: 4, half: if storm { 3 } else { 4 },
        guard_half: if storm { 7 } else { 9 }, horns: true, square: false, palette }, false);
    if storm {
        // Forked crystalline tip, with open air between the prongs.
        for y in 4..17 { for x in 11..13 { grid[y*W+x] = None; } }
    } else {
        // Alternating organic barbs keep this recognizable without its colour.
        for (i, y) in (14..42).step_by(6).enumerate() {
            let side = if i % 2 == 0 { -1 } else { 1 };
            for step in 0..4 {
                let x = (if side < 0 { 8 } else { 15 }) + side * step;
                grid[(y-step as usize)*W+x as usize] = Some(Cell { rgb: [164, 190, 85], finish: DULL, depth: 0.004 });
            }
        }
    }
    grid
}

fn effect(tier: u8, frame: usize) -> Vec<Option<Cell>> {
    let solid = body(tier);
    let mut grid = vec![None; W*H];
    let mut put = |x: usize, y: usize, rgb| {
        if x < W && y < 44 && solid[y*W+x].is_none() {
            grid[y*W+x] = Some(Cell { rgb, finish: 1.1, depth: 0.006 });
        }
    };
    if tier == 7 {
        for y in 7..39 {
            let offset = ((y / 3 + frame) % 4).min(2);
            let side = if (y / 8 + frame / 3) % 2 == 0 { 7-offset } else { 16+offset };
            if (y+frame)%9 < 6 { put(side, y, [115, 228, 255]); }
        }
        for y in 7..15 { put(11 + (frame+y)%2, y, [226, 255, 255]); }
    } else {
        for lane in 0..3 {
            let y = 14 + (frame*2 + lane*11)%28;
            let x = if lane%2 == 0 { 6 } else { 17 };
            put(x, y, [153, 209, 56]);
            put(x, y+1, [88, 144, 31]);
        }
    }
    grid
}

pub(super) fn icon_grid(tier: u8) -> Vec<Option<Cell>> {
    let mut grid = body(tier);
    for (cell, fx) in grid.iter_mut().zip(effect(tier, 2)) { if cell.is_none() { *cell = fx; } }
    grid
}

static FX: LazyLock<Vec<Vec<Vec<Vertex3>>>> = LazyLock::new(||
    (7..=8).map(|tier| (0..12).map(|frame| extrude(&effect(tier,frame))).collect()).collect());

pub(super) fn draw_effect(m: &mut Model, frame: Mat4, tier: u8, time: f32) {
    append(m, frame, &FX[(tier-7) as usize][(time.max(0.0)*12.0) as usize%12]);
}
