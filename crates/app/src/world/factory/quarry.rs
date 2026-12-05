//! Excavation geometry and block output for drills and standalone quarries.
//! The excavation cursor walks one layer row by row, then steps down.
use glam::{IVec3, Vec3};
use super::{Kind, Node, blocks::Material};
use crate::world::World;

#[derive(serde::Deserialize)]
struct RailWork {
    mode: u32,
    route_cells: u32,
}
static RAIL_WORK: std::sync::LazyLock<Option<RailWork>> = std::sync::LazyLock::new(|| {
    ron::from_str(include_str!("../../../../../assets/rail_work.ron")).ok()
});

/// Capped route length for a drill in rail-work mode (parity MP20-08).
pub fn rail_route_cap(n: &Node) -> Option<u32> {
    let cfg = RAIL_WORK.as_ref()?;
    (n.kind == Kind::MiningDrill && n.mode == cfg.mode).then_some(cfg.route_cells)
}

#[derive(serde::Deserialize)]
struct Bucketwheel {
    max_cells: u32,
}
static BUCKETWHEEL: std::sync::LazyLock<Option<Bucketwheel>> = std::sync::LazyLock::new(|| {
    ron::from_str(include_str!("../../../../../assets/bucketwheel.ron")).ok()
});

/// Finite excavation budget for a Face-shape quarry (parity B-IE-06).
pub fn face_budget(n: &Node) -> Option<u32> {
    let cfg = BUCKETWHEEL.as_ref()?;
    (n.kind == Kind::Quarry && n.quarry.shape == Shape::Face).then_some(cfg.max_cells)
}

#[derive(serde::Deserialize)]
#[allow(dead_code)]
struct Impact {
    bore_mode: u32,
    body_cells: u32,
    energy_per_radius: u32,
    debris_per_radius: u32,
    fire_percent: u32,
}
static IMPACT: std::sync::LazyLock<Option<Impact>> = std::sync::LazyLock::new(|| {
    match ron::from_str(include_str!("../../../../../assets/impact.ron")) {
        Ok(v) => Some(v),
        Err(e) => {
            eprintln!("impact.ron: {e}");
            None
        }
    }
});

#[derive(serde::Deserialize)]
struct OrbitalDeposit {
    deposit_cells: u32,
}
static ORBITAL: std::sync::LazyLock<Option<OrbitalDeposit>> = std::sync::LazyLock::new(|| {
    ron::from_str(include_str!("../../../../../assets/orbital_deposit.ron")).ok()
});

/// Finite deposit size for a quarry working an orbital body.
pub fn orbital_deposit_cap(n: &Node) -> Option<u32> {
    let cfg = ORBITAL.as_ref()?;
    (n.kind == Kind::Quarry).then_some(cfg.deposit_cells)
}

/// Finite body size for a laser-bore drill (parity A05-11).
pub fn body_budget(n: &Node) -> Option<u32> {
    let cfg = IMPACT.as_ref()?;
    (n.kind == Kind::MiningDrill && n.mode == cfg.bore_mode).then_some(cfg.body_cells)
}

/// Crater radius (cells), debris stacks and fire chance percent for an impact energy.
pub fn impact_crater(energy: u32) -> Option<(u32, u32, u32)> {
    let cfg = IMPACT.as_ref()?;
    let r = energy / cfg.energy_per_radius.max(1);
    Some((r, r * cfg.debris_per_radius, cfg.fire_percent))
}

/// Footprint width in metres for each drill mode.
pub const WIDTHS: [i32; 3] = [3, 9, 15];
pub const DEPTH_M: i32 = 24;
pub const MAX_DEPTH_M: i32 = 48;
pub const MIN_WIDTH_M: u8 = 3;
pub const MAX_WIDTH_M: u8 = 31;
pub const THROTTLES: [u8; 4] = [25, 50, 75, 100];
pub(super) const ENERGY_PER_M3: u32 = 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Shape {
    #[default]
    Rectangle,
    Ellipse,
    /// Half-ellipsoid pit: the ellipse footprint narrows to a point at full depth.
    Bowl,
    /// Bucketwheel cut: removes a vertical face from the controller's floor
    /// level upward, advancing away from the controller one slice at a time.
    Face,
    /// Full ellipsoid hollowed out below the controller, centred at half depth.
    Sphere,
    /// Half-ellipsoid cavity widest at full depth, narrowing to a point at the top.
    Dome,
    /// Elliptical tube cross-section (width x depth) running the full length.
    Tunnel,
    /// Rectangular moat: only the outermost ring of the footprint is excavated.
    Fortress,
}

impl Shape {
    pub fn code(self) -> u8 { self as u8 }

    pub fn from_code(code: u8) -> Option<Self> {
        [Self::Rectangle, Self::Ellipse, Self::Bowl, Self::Face, Self::Sphere, Self::Dome, Self::Tunnel, Self::Fortress].get(usize::from(code)).copied()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Settings {
    /// Zero dimensions use the original square selected by the machine mode.
    pub width: u8,
    pub length: u8,
    pub shape: Shape,
    pub throttle: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self { width: 0, length: 0, shape: Shape::Rectangle, throttle: 100 }
    }
}

impl Settings {
    pub(super) fn valid(self) -> bool {
        let dimensions = MIN_WIDTH_M..=MAX_WIDTH_M;
        ((self.width == 0 && self.length == 0)
            || (dimensions.contains(&self.width) && dimensions.contains(&self.length)))
            && THROTTLES.contains(&self.throttle)
    }
}

pub fn speed(n: &Node) -> f32 {
    let rate = if n.kind == Kind::Quarry { 4 << n.upgrade.min(2) } else { 2 * (1 + n.upgrade) };
    let throttle = if n.kind == Kind::Quarry { n.quarry.throttle } else { 100 };
    rate as f32 * f32::from(throttle) / 100.0
}

/// World cell the drill head is working on, derived from the saved cursor
/// (`Node::excavation`), so it needs no save field and old saves resume at start.
pub fn head_cell(p: IVec3, n: &Node, size: i32) -> Option<IVec3> {
    n.kind.excavates().then(|| Path::new(p, n, size)).and_then(|path| path.next(n.excavation)).map(|(_, c)| c)
}

pub fn demand(n: &Node) -> f32 {
    speed(n) * ENERGY_PER_M3 as f32
}

#[derive(Clone, Copy)]
pub(crate) struct Path {
    /// Minimum corner of the pit at the controller's level.
    pub origin: IVec3,
    pub width: i32,
    pub length: i32,
    pub shape: Shape,
    pub depth: i32,
    serpentine: bool,
    /// Direction a face cut advances; only read by `Shape::Face`.
    advance: IVec3,
}

pub(super) struct RectangularExcavationJob {
    path: Path,
    next_index: u32,
}

impl RectangularExcavationJob {
    pub(super) const OPERATION_ID: &'static str = "axiom:quarry/rectangle";

    pub(super) fn resume(path: Path, next_index: u32) -> Option<Self> {
        const MAX_CELLS_PER_METRE: i32 = 4;
        let max_side = i32::from(MAX_WIDTH_M) * MAX_CELLS_PER_METRE;
        let max_depth = MAX_DEPTH_M * MAX_CELLS_PER_METRE;
        if path.shape != Shape::Rectangle
            || !(1..=max_side).contains(&path.width)
            || !(1..=max_side).contains(&path.length)
            || !(1..=max_depth).contains(&path.depth)
        {
            return None;
        }
        path.origin.x.checked_add(path.width - 1)?;
        path.origin.y.checked_sub(path.depth)?;
        path.origin.z.checked_add(path.length - 1)?;
        (next_index <= path.limit()).then_some(Self { path, next_index })
    }

    fn next_cell(self) -> Option<(u32, IVec3)> {
        (self.next_index < self.path.limit())
            .then(|| (self.next_index, self.path.cell(self.next_index)))
    }
}

impl Path {
    pub fn placement_preview(p: IVec3, size: i32, player: Vec3) -> Self {
        let mut n = Node::new(Kind::Quarry);
        n.facing = placement_facing(p, size, player);
        Self::new(p, &n, size)
    }

    pub fn new(p: IVec3, n: &Node, size: i32) -> Self {
        let preset = width_m(n.mode);
        let custom = n.kind == Kind::Quarry && n.quarry.width != 0;
        let (w, l) = if custom {
            (i32::from(n.quarry.width), i32::from(n.quarry.length))
        } else {
            (preset, preset)
        };
        let mut origin = p - IVec3::new(w / 2, 0, l / 2) * size;
        if n.kind == Kind::Quarry {
            // Keep the closest edge one controller face away, even for even widths.
            origin += match n.facing {
                IVec3::X => IVec3::X * (1 + w / 2),
                IVec3::NEG_X => IVec3::NEG_X * (w - w / 2),
                IVec3::Z => IVec3::Z * (1 + l / 2),
                _ => IVec3::NEG_Z * (l - l / 2),
            } * size;
        }
        Self {
            origin,
            width: w * size,
            length: l * size,
            shape: if n.kind == Kind::Quarry { n.quarry.shape } else { Shape::Rectangle },
            depth: configured_depth(n.target) * size,
            serpentine: n.kind == Kind::Quarry && (custom || n.quarry.shape != Shape::Rectangle),
            advance: n.facing,
        }
    }

    pub fn layer(self) -> u32 { (self.width * self.length) as u32 }

    pub fn limit(self) -> u32 { self.layer() * self.depth as u32 }

    /// Face cut: each slice is `across × depth` cells, cut top-down, and
    /// slices step away from the controller along its facing.
    fn face_cell(self, i: i32) -> IVec3 {
        let along_x = self.advance.x != 0;
        let (across, ahead) = if along_x { (self.length, self.width) } else { (self.width, self.length) };
        let slice_cells = across * self.depth;
        let slice = (i / slice_cells) % ahead;
        let within = i % slice_cells;
        let col = within % across;
        let y = self.origin.y + self.depth - 1 - within / across;
        let forward = if self.advance.x + self.advance.z >= 0 { slice } else { ahead - 1 - slice };
        let (x, z) = if along_x { (forward, col) } else { (col, forward) };
        IVec3::new(self.origin.x + x, y, self.origin.z + z)
    }

    pub fn cell(self, index: u32) -> IVec3 {
        let i = index as i32;
        if self.shape == Shape::Face {
            return self.face_cell(i);
        }
        let row = (i / self.width) % self.length;
        let col = i % self.width;
        let col = if self.serpentine && row % 2 == 1 { self.width - 1 - col } else { col };
        self.origin + IVec3::new(
            col,
            -1 - i / (self.width * self.length),
            row,
        )
    }

    pub fn includes(self, p: IVec3) -> bool {
        if matches!(self.shape, Shape::Rectangle | Shape::Face) { return true; }
        let dx = i64::from(2 * (p.x - self.origin.x) + 1 - self.width);
        let dz = i64::from(2 * (p.z - self.origin.z) + 1 - self.length);
        let w = i64::from(self.width);
        let l = i64::from(self.length);
        if self.shape == Shape::Fortress {
            // Two-cell-thick moat on footprints large enough to keep an interior island.
            let (tx, tz) = (if w >= 7 { w - 4 } else { w - 2 }, if l >= 7 { l - 4 } else { l - 2 });
            return dx.abs() >= tx || dz.abs() >= tz;
        }
        if self.shape == Shape::Ellipse {
            return (dx * l).pow(2) + (dz * w).pow(2) <= (w * l).pow(2);
        }
        let d = i64::from(self.depth.max(1));
        let mut dy = i64::from(2 * (self.origin.y - 1 - p.y) + 1);
        if self.shape == Shape::Tunnel {
            dy -= d;
            return (2 * dx * d).pow(2) + (dy * w).pow(2) <= (2 * w * d).pow(2);
        }
        if self.shape == Shape::Sphere {
            dy -= d;
        } else if self.shape == Shape::Dome {
            dy -= 2 * d;
        }
        (2 * dx * l * d).pow(2) + (2 * dz * w * d).pow(2) + (dy * w * l).pow(2)
            <= (2 * w * l * d).pow(2)
    }

    pub fn next(self, from: u32) -> Option<(u32, IVec3)> {
        if self.shape == Shape::Rectangle && self.serpentine {
            return RectangularExcavationJob::resume(self, from)?.next_cell();
        }
        (from..self.limit()).find_map(|i| {
            let p = self.cell(i);
            self.includes(p).then_some((i, p))
        })
    }

    pub fn depth_m(self, cell: IVec3, size: i32) -> i32 {
        if self.shape == Shape::Face {
            // Distance advanced into the face rather than depth below ground.
            let d = match self.advance {
                IVec3::X => cell.x - self.origin.x,
                IVec3::NEG_X => self.origin.x + self.width - 1 - cell.x,
                IVec3::Z => cell.z - self.origin.z,
                _ => self.origin.z + self.length - 1 - cell.z,
            };
            return d.max(0) / size + 1;
        }
        (self.origin.y - cell.y - 1) / size + 1
    }
}

pub const DIRECTIONS: [(&str, IVec3); 4] = [
    ("North", IVec3::NEG_Z),
    ("East", IVec3::X),
    ("South", IVec3::Z),
    ("West", IVec3::NEG_X),
];

pub(super) fn placement_facing(p: IVec3, size: i32, player: Vec3) -> IVec3 {
    let away = p.as_vec3() + Vec3::splat(size as f32 * 0.5) - player;
    if away.x.abs() > away.z.abs() {
        if away.x > 0.0 { IVec3::X } else { IVec3::NEG_X }
    } else if away.z > 0.0 {
        IVec3::Z
    } else {
        IVec3::NEG_Z
    }
}

pub fn direction(n: &Node) -> usize {
    DIRECTIONS.iter().position(|&(_, facing)| facing == n.facing).unwrap_or(0)
}

pub fn configured_depth(target: u32) -> i32 {
    if target == 0 { DEPTH_M } else { target.min(MAX_DEPTH_M as u32) as i32 }
}

/// Mining drill mode of the one-metre heat-line laser bore.
pub const LASER_MODE: u32 = 3;

pub fn width_m(mode: u32) -> i32 {
    if mode == LASER_MODE {
        return 1;
    }
    WIDTHS[(mode as usize).min(WIDTHS.len() - 1)]
}

/// Cells in one layer.
pub fn layer(size: i32, mode: u32) -> i32 {
    let w = width_m(mode) * size;
    w * w
}

/// Cursor value at which the whole volume is excavated.
pub fn limit(size: i32, mode: u32, target: u32) -> i32 {
    layer(size, mode) * configured_depth(target) * size
}

pub(super) fn max_limit(size: i32, mode: u32) -> i32 {
    limit(size, mode, MAX_DEPTH_M as u32)
}

/// Cursor position relative to the drill anchor, in cells.
pub fn offset(index: i32, size: i32, mode: u32) -> IVec3 {
    let w = width_m(mode) * size;
    let half = width_m(mode) / 2 * size;
    IVec3::new(index % w - half, -1 - index / (w * w), (index / w) % w - half)
}

#[cfg(test)]
pub(super) fn cell(p: IVec3, n: &Node, size: i32) -> IVec3 {
    Path::new(p, n, size).cell(n.excavation)
}

pub(super) enum Product {
    Sediment(super::placer::Feed),
    Resource(usize, u32),
    Block(Material),
}

impl Product {
    pub(super) fn fits(&self, n: &Node) -> bool {
        match *self {
            Self::Sediment(feed) => n.placer.feed.fits(feed),
            Self::Resource(i, count) => n.output[i] <= super::CAPACITY - count,
            Self::Block(material) => n.blocks.output[material.index()] < super::CAPACITY,
        }
    }

    pub(super) fn store(self, world: &mut World, n: &mut Node) {
        match self {
            Self::Sediment(feed) => n.placer.feed.add(feed),
            Self::Resource(i, count) => {
                n.output[i] += count;
                world.factory.stats.made(i, count);
            }
            Self::Block(material) => n.blocks.output[material.index()] += 1,
        }
    }
}

pub(super) fn product(
    world: &World, n: &Node, cell: IVec3, block: crate::world::BlockId, size: i32,
) -> Result<Option<Product>, &'static str> {
    use crate::world::{BlockId as B, expedition, travel::panning};
    use super::placer;

    if n.kind == Kind::Quarry && n.placer.enabled {
        let feed = if block == B::Paydirt {
            Some(placer::Feed::from_grade(placer::PAYDIRT_GRADE, placer::cell_volume(size)))
        } else {
            panning::wet_bed(world, cell, block)
                .and_then(|bed| panning::feed(world, bed))
                .map(|(_, feed)| feed)
        };
        return Ok(feed.map(Product::Sediment));
    }
    if block == B::Bedrock {
        return Err("Bedrock reached");
    }
    if block == B::Air {
        return Ok(None);
    }
    let shaft = n.kind == Kind::MiningDrill && n.mode == 0;
    if shaft && let Some(i @ (0..=3 | 5)) = expedition::resource(block) {
        return Ok(Some(Product::Resource(i, placer::cell_volume(size))));
    }
    Material::from_block(block)
        .filter(|m| !shaft || m.index() < Material::LEGACY_COUNT)
        .map(|m| Some(Product::Block(m)))
        .ok_or("Obstruction in shaft")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shaft_mode_keeps_the_original_cursor_layout() {
        for size in [1, 2, 4] {
            let width = 3 * size;
            let layer = width * width;
            for index in [0, 1, width, layer - 1, layer, layer * 5 + 7] {
                let old = IVec3::new(index % width - size, -1 - index / layer, (index / width) % width - size);
                assert_eq!(offset(index, size, 0), old);
            }
            assert_eq!(limit(size, 0, 0), layer * 24 * size);
        }
    }

    #[test]
    fn a_quarry_covers_its_square_once_per_layer_and_stays_centred() {
        let size = 1;
        let w = width_m(2);
        let mut seen = std::collections::HashSet::new();
        for index in 0..layer(size, 2) {
            let o = offset(index, size, 2);
            assert_eq!(o.y, -1);
            assert!(o.x.abs() <= w / 2 && o.z.abs() <= w / 2);
            assert!(seen.insert((o.x, o.z)));
        }
        assert_eq!(seen.len() as i32, w * w);
        assert_eq!(offset(layer(size, 2), size, 2).y, -2);
        assert_eq!(limit(size, 2, 0), w * w * 24);
    }

    #[test]
    fn depth_counts_whole_metres_at_fine_cell_sizes() {
        let path = Path::new(IVec3::ZERO, &Node::new(Kind::Quarry), 4);
        let depth = |index| path.depth_m(path.cell(index), 4);
        assert_eq!(depth(0), 1);
        assert_eq!(depth(path.layer() * 4 - 1), 1);
        assert_eq!(depth(path.layer() * 4), 2);
    }
}
