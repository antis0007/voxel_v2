//! Metre-sized village details sampled on the same cardinal grid as their walls.
use crate::{BlockId as B, WorldSampleConfig};
use glam::{IVec3, Vec2, Vec3, Vec3Swizzles};

pub(crate) fn enabled(cfg: &WorldSampleConfig) -> bool {
    cfg.generator_version >= engine_voxel::LIVED_IN_VILLAGES_GENERATOR && cfg.voxel_meters() <= 0.5
}

pub(crate) fn planter(x: f32, y: f32, step: f32) -> Option<B> {
    let x = x.abs();
    if !(2.0..3.75).contains(&x) {
        return None;
    }
    if y < 0.0 {
        return Some(B::Cobblestone);
    }
    if y < 0.5 {
        return Some(if x < 2.0 + step || x >= 3.75 - step {
            B::Planks
        } else {
            B::Dirt
        });
    }
    ((0.5..0.5 + step).contains(&y) && (2.75..2.75 + step).contains(&x)).then_some(B::Lavender)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RoomUse {
    Hearth,
    Pantry,
    Workshop,
    Bedroom,
}

/// Walls and circulation are resolved by the caller. The furnishings occupy
/// the sides of the room and leave its central axis clear from door to rear.
pub(crate) fn room(p: Vec3, half: Vec2, step: f32, use_: RoomUse, right: IVec3) -> Option<B> {
    if p.y < 0.0 {
        return None;
    }
    let left = p.x + half.x;
    let right_margin = half.x - p.x;
    let back = half.y - p.z;
    let front = p.z + half.y;

    // A two-metre bed is still a bed at 25 cm. The top layer has a pillow
    // and a dyed cover over its timber frame.
    let bed_end = if use_ == RoomUse::Workshop { 2.0 } else { 2.25 };
    if (0.25..1.5).contains(&left) && (0.25..bed_end).contains(&back) && p.y < 0.5 {
        return Some(if p.y < 0.5 - step {
            B::Planks
        } else if back < 0.75 {
            B::Limestone
        } else {
            B::Bed
        });
    }

    if left < step && (0.5..0.5 + step).contains(&front) && (1.5..1.5 + step).contains(&p.y) {
        return B::torch_for_face(right, Vec3::Y);
    }

    if use_ == RoomUse::Hearth && (0.25..1.75).contains(&right_margin) && back < 1.25 {
        // Recessed fireplace opening, solid back and timber-free firebox.
        if p.y < step
            || back < 0.5
            || !(0.75..1.25).contains(&right_margin)
            || (0.75..1.0 + step).contains(&p.y)
        {
            if p.y < 1.0 + step {
                return Some(B::Cobblestone);
            }
        }
        if back < 0.5 && (1.0..4.0).contains(&p.y) {
            return Some(B::Cobblestone);
        }
    }

    // Shelf tiers run along the wall, rather than filling the room with
    // repeated interactable crate blocks.
    if matches!(use_, RoomUse::Pantry | RoomUse::Workshop)
        && back < 0.5
        && (0.25..2.5).contains(&right_margin)
        && ((0.5..0.5 + step).contains(&p.y) || (1.5..1.5 + step).contains(&p.y))
    {
        return Some(B::Planks);
    }

    // Worktop or seat beside the front half of the right wall, complete
    // with legs and open space below the middle.
    if (0.25..1.0).contains(&right_margin) && (1.0..3.0).contains(&front) {
        let top = if use_ == RoomUse::Workshop { 0.75 } else { 0.5 };
        if (top..top + step).contains(&p.y) {
            return Some(B::Planks);
        }
        if p.y < top && (front < 1.5 || front >= 2.5) {
            return Some(B::Log);
        }
    }
    None
}

#[derive(Clone, Copy)]
pub(crate) struct Cottage {
    pub(crate) half: Vec2,
    plate: f32,
    pitch: f32,
    use_: RoomUse,
}

impl Cottage {
    pub(crate) fn for_lot(lot: u32) -> Self {
        match lot % 3 {
            0 => Self {
                half: Vec2::splat(4.5),
                plate: 4.0,
                pitch: 0.55,
                use_: RoomUse::Hearth,
            },
            1 => Self {
                half: Vec2::new(4.0, 4.5),
                plate: 3.5,
                pitch: 0.65,
                use_: RoomUse::Pantry,
            },
            _ => Self {
                half: Vec2::new(4.5, 4.0),
                plate: 4.0,
                pitch: 0.45,
                use_: RoomUse::Workshop,
            },
        }
    }

    pub(crate) fn eaves(self) -> Vec2 {
        self.half + Vec2::splat(0.5)
    }

    pub(crate) fn roof_height(self, x: f32) -> f32 {
        self.plate + (self.half.x - x.abs()) * self.pitch
    }

    pub(crate) fn sample(self, p: Vec3, step: f32, masonry: B, right: IVec3) -> Option<B> {
        let width = self.half.x;
        let depth = self.half.y;
        if !p.xz().abs().cmplt(self.eaves()).all() {
            return None;
        }
        let inside = p.x.abs() < width && p.z.abs() < depth;
        if p.y < 0.0 {
            if !inside && p.z < -depth {
                return planter(p.x, p.y, step);
            }
            if inside && p.y >= -step {
                return Some(B::Planks);
            }
            return inside.then_some(masonry);
        }

        // The chimney sits directly over the back of the hearth and projects
        // through the nearer slope. The front windows remain clear.
        if self.use_ == RoomUse::Hearth
            && (0.75..1.75).contains(&(width - p.x))
            && (0.5..1.0).contains(&(depth - p.z))
            && (0.75..6.5).contains(&p.y)
        {
            return Some(B::Cobblestone);
        }

        let row = (p.y / step).floor();
        let upper = (self.roof_height(p.x) / step).floor();
        let lower = (self.roof_height(p.x.abs() + step) / step).floor();
        if (lower..=upper).contains(&row) {
            return Some(B::RoofTiles);
        }
        if row > upper {
            return Some(B::Air);
        }
        if !inside {
            // Two planted boxes flank the front approach beyond its central aisle.
            return if p.z < -depth {
                planter(p.x, p.y, step)
            } else {
                None
            };
        }

        let side = p.x.abs() >= width - 0.5;
        let end = p.z.abs() >= depth - 0.5;
        if side || end {
            let front = p.z < 0.0 && end;
            if front && p.x.abs() < 1.0 && p.y < 2.5 {
                return Some(B::Air);
            }
            let along = if side { p.z } else { p.x };
            let window = (along.abs() - 2.0).abs();
            if !(side && end) && window < 0.75 && (1.0..2.25).contains(&p.y) {
                // A single narrow glazing row reads as a recessed frame.
                let inset = if side {
                    width - p.x.abs()
                } else {
                    depth - p.z.abs()
                };
                return Some(if inset < 0.5 - step {
                    B::Air
                } else {
                    B::WindowGlass
                });
            }
            let sill = window < 1.0 && (0.75..1.0).contains(&p.y);
            let beam = (self.plate - step..self.plate).contains(&p.y);
            let jamb = front && (1.0..1.0 + step).contains(&p.x.abs()) && p.y < 2.75;
            return Some(if (side && end) || beam || jamb || sill {
                B::Log
            } else if p.y < 0.5 {
                masonry
            } else {
                B::Limestone
            });
        }

        // Ceiling beam across the two enclosed bays of the house.
        if p.y >= self.plate - step && p.y < self.plate && p.z.abs() < 0.5 {
            return Some(B::Log);
        }
        room(p, self.half - Vec2::splat(0.5), step, self.use_, right).or(Some(B::Air))
    }
}
