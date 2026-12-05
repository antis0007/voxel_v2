//! Architectural vocabulary for the Romantic realms: silhouette, order, relief.
//! All dimensions are metres. Openings return Air intentionally, so terrain and
//! foliage cannot fill a portico. Historical generators never call this module.
use crate::BlockId as B;
use glam::Vec3;

#[derive(Clone, Copy)]
pub(crate) struct Palette {
    pub stone: B,
    pub shaft: B,
    pub trim: B,
    pub floor: B,
}

pub(crate) const INFERNAL: Palette = Palette {
    stone: B::Basalt,
    shaft: B::CarvedSandstone,
    trim: B::GildedRelief,
    floor: B::WeatheredBricks,
};
pub(crate) const IVORY: Palette = Palette {
    stone: B::WeatheredBricks,
    shaft: B::Limestone,
    trim: B::CarvedSandstone,
    floor: B::InlaidMarble,
};
pub(crate) const FOREST: Palette = Palette {
    stone: B::WeatheredBricks,
    shaft: B::Limestone,
    trim: B::WeatheredBricks,
    floor: B::WeatheredBricks,
};

/// A real stepped base, tapered shaft and spreading capital. At fine voxel
/// scales the eight flutes alter the silhouette; the broad order survives LOD.
pub(crate) fn column(p: Vec3, height: f32, radius: f32, palette: Palette) -> Option<B> {
    if p.y < 0.0 || p.y >= height {
        return None;
    }
    let r = p.x.hypot(p.z);
    if r > radius * 1.65 {
        return None;
    }
    let width = if p.y < 1.0 {
        radius * 1.6
    } else if p.y < 2.0 {
        radius * 1.25
    } else if p.y > height - 1.0 {
        radius * 1.6
    } else if p.y > height - 2.2 {
        radius * 1.25
    } else {
        radius * (1.0 - p.y / height * 0.14) - 0.10 * (p.z.atan2(p.x) * 8.0).cos().max(0.0)
    };
    (r < width).then_some(if p.y > height - 2.2 {
        palette.trim
    } else {
        palette.shaft
    })
}

/// A continuous arcade, with deep voussoirs, imposts and a projecting cornice.
/// X runs along the facade, Z through it. Unlike rectangular cutouts the
/// spring and crown have different rhythms, readable in silhouette at dusk.
pub(crate) fn arcade(p: Vec3, half: f32, height: f32, pitch: f32, palette: Palette) -> Option<B> {
    if p.x.abs() > half || p.z.abs() > 2.4 || !(0.0..height + 2.0).contains(&p.y) {
        return None;
    }
    let along = (p.x + pitch * 0.5).rem_euclid(pitch) - pitch * 0.5;
    let crown = height - 3.0;
    let spring = height * 0.49;
    let arch =
        (along / (pitch * 0.36)).powi(2) + ((p.y - spring).max(0.0) / (crown - spring)).powi(2);
    let cornice = p.y >= height - 0.6;
    let impost = (p.y - spring).abs() < 0.55;
    if cornice {
        // Dentils cast separate dark marks underneath the long bright ledge.
        if p.y < height + 0.5 || (p.z.abs() < 1.7 && along.rem_euclid(2.0) < 1.0) {
            return Some(palette.trim);
        }
        return None;
    }
    if arch < 1.0 {
        return Some(B::Air);
    }
    if p.z.abs() > if impost { 2.1 } else { 1.5 } {
        return None;
    }
    Some(if arch < 1.40 || impost {
        palette.shaft
    } else {
        palette.stone
    })
}

#[derive(Clone, Copy)]
pub(crate) struct RuinColumn {
    pub local: Vec3,
    pub half: f32,
    pub length: f32,
    pub height: f32,
    pub palette: Palette,
    pub broken: bool,
    pub seed: u32,
}

impl RuinColumn {
    pub(crate) fn block(&self, world_y: f32) -> Option<B> {
        let p = Vec3::new(self.local.x, world_y - self.local.y, self.local.z);
        let (half, length, h, a) = (self.half, self.length, self.height, self.palette);
        if p.x.abs() > half + 4.0 || p.z.abs() > length + 5.0 || p.y < -14.0 || p.y > h + 8.0 {
            return None;
        }
        // Three shallow stylobate steps and buttressed foundations meet the ground.
        if p.y < 0.0 {
            let step = ((-p.y) * 4.0).floor().min(12.0) * 0.25;
            if p.x.abs() < half + step && p.z.abs() < length + step {
                let reclaimed = self.broken
                    && p.y > -1.0
                    && p.x.abs() > half - 3.0
                    && crate::hash3(p.x.floor() as i32, 91, p.z.floor() as i32, self.seed) > 0.61;
                return Some(if reclaimed {
                    B::Grass
                } else if p.y > -1.0 {
                    a.floor
                } else {
                    a.stone
                });
            }
            return None;
        }
        let bay = (p.z + length - 1.5).rem_euclid(7.0) - 3.5;
        let row = (p.x.abs() - (half - 1.2)).abs();
        let wear = crate::hash3(
            ((p.z + length) / 7.0).floor() as i32,
            self.seed as i32,
            p.x.signum() as i32,
            0x5255_494e,
        );
        let column_h = if self.broken && wear < 0.27 {
            h * (0.28 + wear)
        } else {
            h
        };
        if let Some(b) = column(Vec3::new(row, p.y, bay), column_h, 0.85, a) {
            return Some(b);
        }
        if self.broken
            && a.trim == B::WeatheredBricks
            && a.floor == B::WeatheredBricks
            && wear > 0.58
            && p.x.abs() > half - 0.3
            && p.x.abs() < half + 1.0
            && bay.abs() < 1.2
            && (2.0..h * (wear - 0.12)).contains(&p.y)
            && (p.y + bay * 2.0).rem_euclid(3.0) < 2.0
        {
            return Some(B::GloamingLeaves);
        }
        let moulding = if p.y < h + 0.5 {
            1.6
        } else if p.y < h + 1.5 {
            1.0
        } else {
            1.7
        };
        let side = row < moulding && p.z.abs() < length;
        if side && (h..h + 2.0).contains(&p.y) && (!self.broken || wear > 0.27) {
            return Some(if (h + 0.5..h + 1.5).contains(&p.y) {
                a.trim
            } else {
                a.shaft
            });
        }
        // A weathered pediment gives each surviving end a recognizable crown.
        let gable = h + 7.0 - (p.x.abs() / half) * 5.0;
        if (p.z - length + 1.0).abs() < 1.5
            && p.x.abs() < half
            && p.y >= h + 2.0
            && (p.y - gable).abs() < 0.8
            && (!self.broken || p.x < half * 0.35)
        {
            return Some(a.shaft);
        }
        // A tall triumphal opening terminates the procession. Side columns and
        // the empty court keep the composition legible through the forest.
        if let Some(b) = arcade(
            Vec3::new(p.x, p.y, p.z - length + 1.0),
            half,
            h,
            half * 2.0,
            a,
        ) {
            return Some(b);
        }
        if p.x.abs() < half && p.z.abs() < length {
            if self.broken && p.y < 1.4 && p.x.abs() > half - 4.0 && wear < 0.27 && bay.abs() < 2.0
            {
                return Some(a.shaft);
            }
            return Some(B::Air);
        }
        None
    }
}
