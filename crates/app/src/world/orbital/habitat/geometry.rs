use super::*;
use engine_worldgen::station::{self, Plan};

const LEGACY_MIN: IVec3 = IVec3::new(2, -3, -9);
const LEGACY_SIZE: IVec3 = IVec3::new(29, 18, 18);
pub const LEGACY_CELLS: usize = 29 * 18 * 18;

/// One-metre gas cells of a habitat, in metres local to its origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grid {
    pub min: IVec3,
    pub size: IVec3,
}

impl Default for Grid {
    fn default() -> Self { Self { min: LEGACY_MIN, size: LEGACY_SIZE } }
}

/// Bore of a ring-deck habitat, metres: the station plan wraps round its
/// floor instead of standing past the endcap as a flat wing. Habitats without
/// one keep the config drum.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bore {
    pub radius_m: i32,
    pub length_m: i32,
    /// Clear height under a glazed inner roof, metres; 0 leaves the bore open
    /// to its axis. A roofed bore is a wheel: the hub side of the glass is space.
    #[serde(default)]
    pub roof_m: i32,
    /// Station plans laid side by side along the axis.
    #[serde(default = "one")]
    pub bands: i32,
    /// A lit line down the axis, as a long cylinder's daylight.
    #[serde(default)]
    pub sun: bool,
}

fn one() -> i32 { 1 }

/// Floor arc one station plan is given round the bore, metres.
const SEGMENT_ARC_M: f32 = 60.0;
/// Thickness of a wheel's glazed roof, metres. A one-metre gas cell cannot
/// touch both faces of it, whatever way the roof leans through the grid.
pub(super) const ROOF_SHELL_M: f32 = 2.0;

impl Bore {
    pub fn valid(&self) -> bool {
        (4..=40).contains(&self.radius_m) && (8..=64).contains(&self.length_m)
            && (self.roof_m == 0 || (6..=self.radius_m - 6).contains(&self.roof_m))
            && (1..=4).contains(&self.bands) && self.length_m / self.bands >= 8
    }
    fn circumference(&self) -> f32 { std::f32::consts::TAU * self.radius_m as f32 }
    /// Station plans laid end to end round the floor.
    fn segments(&self) -> i32 {
        (((self.circumference() - 2.0 * ARRIVAL_ARC_M) / SEGMENT_ARC_M) as i32).max(1)
    }
    /// Axis distance of the roof's lit face; `None` for an open bore.
    pub fn roof(&self) -> Option<f32> { (self.roof_m > 0).then(|| (self.radius_m - self.roof_m) as f32) }
    /// Whether a point this far off the axis is inside the pressure hull's air.
    pub fn holds_air(&self, radial: f32) -> bool {
        radial < self.radius_m as f32 + 1.0 && self.roof().is_none_or(|roof| radial >= roof)
    }
}

/// The station plans of one ring deck and where each lies on the floor.
pub(super) struct Deck {
    pub bore: Bore,
    plans: Vec<Plan>,
}

impl Deck {
    pub fn new(bore: Bore, seed: u32) -> Self {
        let tiles = (bore.bands * bore.segments()) as u32;
        // The first plan is the habitat's own, as a single-plan deck always built it.
        let plans = (0..tiles).map(|k| station::plan(if k == 0 { seed } else {
            engine_core::hash::hash_u32(seed ^ k.wrapping_mul(0x9e37_79b9))
        })).collect();
        Self { bore, plans }
    }

    /// Plan and plan cell of a habitat-local point. Each spine runs round the
    /// floor, rooms open toward the two endcaps and plan height runs inward
    /// from the hull. `None` on the arrival strip and outside the bore.
    fn cell(&self, p: Vec3) -> Option<(&Plan, IVec3)> {
        let bore = self.bore;
        let r = bore.radius_m as f32;
        let along = p.x - 11.0;
        if !(0.0..bore.length_m as f32).contains(&along) { return None; }
        let (down, side) = (r - p.y, p.z);
        let radial = down.hypot(side);
        if radial < 1.0 { return None; }
        let arc = side.atan2(down).rem_euclid(std::f32::consts::TAU) * r - ARRIVAL_ARC_M;
        let span = bore.circumference() - 2.0 * ARRIVAL_ARC_M;
        if arc < 0.0 || arc >= span { return None; }
        let segments = bore.segments();
        let pitch = span / segments as f32;
        let segment = ((arc / pitch) as i32).min(segments - 1);
        let width = bore.length_m as f32 / bore.bands as f32;
        let band = ((along / width) as i32).min(bore.bands - 1);
        let plan = self.plans.get((band * segments + segment) as usize)?;
        Some((plan, IVec3::new((arc - segment as f32 * pitch).floor() as i32, (r - radial).floor() as i32,
            (along - (band as f32 + 0.5) * width).floor() as i32)))
    }

    /// Deck material from the wrapped plans; `None` leaves the bare drum.
    fn block(&self, p: Vec3) -> Option<B> {
        let (plan, cell) = self.cell(p)?;
        // A plan's breach would open onto the drum's own air: that section stays
        // sealed behind its bulkhead instead.
        if cell.cmpge(plan.breach.0).all() && cell.cmple(plan.breach.1).all() { return Some(B::RustedSteel); }
        // Door leaves are built for a floor that lies along the world axes; round
        // the drum they would stand askew, so the doorways stay open.
        station::sealed_block(plan, cell).map(|b| match b {
            B::ShieldDoor | B::ShieldDoorZ | B::ShieldDoorUpper | B::ShieldDoorZUpper => B::Air,
            b => b,
        })
    }

    /// Room at a habitat-local point.
    pub fn space(&self, p: Vec3) -> Option<&station::Space> {
        self.cell(p).and_then(|(plan, cell)| plan.space_at(cell))
    }

    /// Whether a gas cell lies in a section sealed behind its bulkhead.
    pub fn sealed(&self, cell: IVec3) -> bool {
        self.space(cell.as_vec3() + Vec3::splat(0.5)).is_some_and(|s| s.kind == station::Kind::Damaged)
    }
}

/// Floor arc kept clear either side of the line the lift passage arrives on, metres.
const ARRIVAL_ARC_M: f32 = 6.0;

impl Grid {
    /// The bore of a ring deck with its hull and one vacuum cell around it.
    fn for_deck(bore: Bore) -> Self {
        let shell = config().shell_m;
        let reach = bore.radius_m + shell + 1;
        let min = IVec3::new(LEGACY_MIN.x, -shell - 1, -reach);
        let max = IVec3::new(11 + bore.length_m + shell + 2, 2 * bore.radius_m + shell + 1, reach);
        Self { min, size: max - min }
    }
    /// The drum box grown to hold `plan` with one vacuum cell around it.
    fn with_wing(plan: &Plan) -> Self {
        let min = LEGACY_MIN.min(wing_origin() + plan.min - IVec3::ONE);
        let max = (LEGACY_MIN + LEGACY_SIZE).max(wing_origin() + plan.max + IVec3::splat(2));
        Self { min, size: max - min }
    }
    pub fn cells(&self) -> usize { (self.size.x * self.size.y * self.size.z) as usize }
    pub fn valid(&self) -> bool {
        self.size.cmpge(IVec3::ONE).all() && self.size.max_element() <= 192
            && self.min.abs().max_element() <= 256 && self.cells() <= 160_000
    }
    pub fn index(&self, p: IVec3) -> Option<usize> {
        let p = p - self.min;
        (p.cmpge(IVec3::ZERO).all() && p.cmplt(self.size).all())
            .then(|| (p.x + self.size.x * (p.z + self.size.z * p.y)) as usize)
    }
    pub fn local(&self, i: usize) -> IVec3 {
        let i = i as i32;
        self.min + IVec3::new(i % self.size.x, i / (self.size.x * self.size.z),
            (i / self.size.x) % self.size.z)
    }
}

/// Habitat-local metre cell of the wing plan's origin: flush past the endcap.
pub(super) fn wing_origin() -> IVec3 {
    IVec3::new(11 + config().length_m + config().shell_m, 0, 0)
}

fn wing_seed(world_seed: u32, cell: glam::IVec2) -> u32 {
    engine_core::hash::hash_u32(world_seed ^ engine_core::hash::hash_u32(
        (cell.x as u32).wrapping_mul(0x9e37_79b9) ^ (cell.y as u32).wrapping_mul(0x85eb_ca6b)))
}

fn legacy_box(local: Vec3) -> bool {
    local.cmpge(LEGACY_MIN.as_vec3()).all() && local.cmplt((LEGACY_MIN + LEGACY_SIZE).as_vec3()).all()
}

/// Grows a drum-only habitat saved before the wing: same gas, bigger grid, wing built next.
pub(super) fn retrofit(world_seed: u32, h: &mut Habitat) {
    if h.wing.is_some() || !h.ready || h.gas.len() != h.grid.cells() { return; }
    let seed = wing_seed(world_seed, h.cell);
    let grid = Grid::with_wing(&station::plan(seed));
    let mut gas = vec![[-1.0; 2]; grid.cells()];
    for (i, q) in h.gas.iter().enumerate() {
        if let Some(j) = grid.index(h.grid.local(i)) { gas[j] = *q; }
    }
    h.gas = gas;
    h.grid = grid;
    h.wing = Some(seed);
    h.ready = false;
    h.retrofit = true;
    h.build_cursor = 0;
    h.volumes.clear();
    h.faces.clear();
    h.dirty.clear();
}

/// Walk-through cut in the drum's far endcap, lined up with the wing hatch.
fn wing_doorway(p: Vec3) -> bool {
    let end = 11.0 + config().length_m as f32;
    (end..end + config().shell_m as f32).contains(&p.x)
        && (0.0..station::HEIGHT as f32).contains(&p.y) && (-1.0..1.0).contains(&p.z)
}

/// Whether a wing gas cell starts at station pressure.
pub(super) fn wing_pressurised(plan: &Plan, cell: IVec3) -> bool {
    plan.pressurised(cell - wing_origin()) || wing_doorway(cell.as_vec3() + Vec3::splat(0.5))
}

/// Room under a habitat-local eye, for the room readout.
pub(super) fn room_at(h: &Habitat, eye: Vec3) -> Option<station::Kind> {
    let seed = h.wing?;
    match h.deck() {
        Some(bore) => {
            let out = Vec3::new(0.0, eye.y - h.radius(), eye.z).normalize_or_zero();
            Deck::new(bore, seed).space(eye + out * 1.2).map(|s| s.kind)
        }
        None => station::plan(seed).space_at((eye - Vec3::Y * 1.2).floor().as_ivec3() - wing_origin()).map(|s| s.kind),
    }
}

impl Habitat {
    pub fn index(&self, p: IVec3) -> Option<usize> { self.grid.index(p) }
    pub fn near(&self, p: Vec3) -> bool {
        p.cmpge(self.grid.min.as_vec3()).all()
            && p.cmplt((self.grid.min + self.grid.size).as_vec3()).all()
    }
    pub fn center(&self) -> Vec3 { self.origin.as_vec3() + Vec3::Y * self.radius() }
    /// Bore radius and length in metres.
    pub fn radius(&self) -> f32 { self.bore.map_or(config().radius_m, |b| b.radius_m) as f32 }
    pub fn length(&self) -> f32 { self.bore.map_or(config().length_m, |b| b.length_m) as f32 }
    /// The bore whose floor carries the station plan; `None` with a flat wing or none.
    pub fn deck(&self) -> Option<Bore> { self.bore.filter(|_| self.wing.is_some()) }
}

/// Bore of a newly registered habitat. Unit tests and
/// `VOXEL_REVIEW_FLAT_WING=1` keep the config drum and the flat wing.
fn new_bore(seed: u32) -> Option<Bore> {
    static FLAT_REVIEW: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if cfg!(test) || *FLAT_REVIEW.get_or_init(|| std::env::var_os("VOXEL_REVIEW_FLAT_WING").is_some()) { return None; }
    // `VOXEL_REVIEW_STATION_FORM=<name>` builds that form at every crown, for captures.
    static FORM_REVIEW: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let forms = &config().forms;
    let named = FORM_REVIEW.get_or_init(|| std::env::var("VOXEL_REVIEW_STATION_FORM").ok())
        .as_ref().and_then(|name| forms.iter().find(|f| &f.name == name));
    let total: u32 = forms.iter().map(|f| f.weight).sum();
    let rolled = || {
        let mut roll = engine_core::hash::hash_u32(seed ^ 0x5f0a_11ed) % total.max(1);
        forms.iter().find(|f| { let hit = roll < f.weight; roll = roll.saturating_sub(f.weight); hit })
    };
    named.or_else(rolled).map(|f| f.bore).or(config().deck).filter(Bore::valid)
}

pub fn register(world: &mut World, cell: glam::IVec2, crown: Vec3, berth: Vec3) -> bool {
    if world.orbital.habitats.habitats.iter().any(|h| h.cell == cell) { return true; }
    if world.orbital.habitats.habitats.len() >= 16 { return false; }
    let tank = config().tank_pressure_pa * config().tank_volume_m3;
    let seed = wing_seed(world.seed, cell);
    let bore = new_bore(seed);
    world.orbital.habitats.habitats.push(Habitat {
        grid: bore.map_or_else(|| Grid::with_wing(&station::plan(seed)), Grid::for_deck),
        wing: Some(seed), bore,
        residents: Vec::new(), populated: false, retrofit: false,
        origin: crown.round().as_ivec3(), berth, cell, build_cursor: 0, ready: false,
        gas: Vec::new(), tank: [tank * 0.21, tank * 0.79],
        cabin: [config().pressure_pa * cabin_volume() * 0.21,
            config().pressure_pa * cabin_volume() * 0.79], escaped: [0.0; 2],
        cycle: -1, doors_open: [false; 2], volumes: Vec::new(), faces: Vec::new(), dirty: BTreeSet::new(),
    });
    true
}

pub fn allows_cell(world: &World, cell: IVec3) -> bool {
    let m = (cell.as_vec3() * world.voxel_scale.meters()).floor().as_ivec3();
    world.orbital.habitats.habitats.iter().any(|h| h.index(m - h.origin).is_some())
        || world.orbital.habitats.building.is_some_and(|(o, grid)| grid.index(m - o).is_some())
}

pub fn protects(world: &World, cell: IVec3) -> bool { allows_cell(world, cell) }

pub fn acceleration(world: &World, position: Vec3) -> Option<Vec3> {
    world.orbital.habitats.habitats.iter().find_map(|h| {
        let p = position - h.origin.as_vec3();
        if !h.ready || !h.near(p) { return None; }
        // The wing is tether-fixed like the entrance passage; only the drum spins.
        let wing = h.deck().is_none() && h.wing.is_some() && p.x >= 11.0 + h.length();
        if p.x < 11.0 || wing { return Some(Vec3::NEG_Y * 9.81); }
        let radial = position - h.center();
        // The axis is X; retaining momentum is the cylinder controller's job.
        Some(Vec3::new(0.0, radial.y, radial.z) * (9.81 / h.radius()))
    })
}

#[cfg(test)]
pub(super) fn material(wing: Option<&Plan>, p: Vec3) -> B { material_for(None, wing, p) }

/// Glazed roof of a wheel and the lamps hung under it; `None` off the roof.
fn wheel_roof(bore: Bore, roof: f32, p: Vec3, radial: f32) -> Option<B> {
    let along = p.x - 11.0;
    let length = bore.length_m as f32;
    if !(0.0..length).contains(&along) || !(roof - ROOF_SHELL_M..roof).contains(&radial) { return None; }
    let r = bore.radius_m as f32;
    let arc = p.z.atan2(r - p.y).rem_euclid(std::f32::consts::TAU) * roof;
    // Ribs about every eight metres round the roof and one down the middle.
    let ribs = (std::f32::consts::TAU * roof / 8.0).round().max(4.0);
    let pitch = std::f32::consts::TAU * roof / ribs;
    let rib = (arc / pitch - (arc / pitch).round()).abs() * pitch < 0.5;
    let keel = (along - length * 0.5).abs() < 0.5;
    if radial >= roof - 1.0 && rib && keel { return Some(B::Sunstone); }
    Some(if rib || keel || along < 1.0 || along >= length - 1.0 { B::SteelBlock } else { B::WindowGlass })
}

/// Outer radius of a wheel's hub and the half-width of its spokes, metres.
const HUB_M: f32 = 5.0;
const SPOKE_HALF_M: f32 = 1.0;

/// A wheel's hub and the four spokes that carry the rim, in the vacuum inside
/// the roof: bare structure, lit so the hub reads from the rim and from outside.
fn wheel_frame(bore: Bore, roof: f32, p: Vec3, radial: f32) -> Option<B> {
    let along = p.x - 11.0 - bore.length_m as f32 * 0.5;
    let (up, side) = (p.y - bore.radius_m as f32, p.z);
    if radial < HUB_M && along.abs() < 5.0 {
        if radial < HUB_M - 2.0 { return None; }
        let lit = radial >= HUB_M - 1.0 && (along.abs() - 3.5).abs() < 0.5;
        return Some(if lit { B::LightStrip } else if along.abs() >= 4.0 { B::HazardPaint } else { B::SteelBlock });
    }
    // Spokes on the diagonals, clear of the arrival strip at the foot of the wheel.
    let across = (up.abs() - side.abs()).abs() * std::f32::consts::FRAC_1_SQRT_2;
    if radial < roof && along.abs() < SPOKE_HALF_M && across < SPOKE_HALF_M {
        return Some(if (radial as i32).rem_euclid(6) == 3 { B::LightStrip } else { B::SteelPlate });
    }
    None
}

/// Block of a habitat-local point; `deck` is the ring deck's, `None` for the config drum.
pub(super) fn material_for(deck: Option<&Deck>, wing: Option<&Plan>, p: Vec3) -> B {
    if let Some(b) = super::super::cargo::security::material(p) { return b; }
    let bore = deck.map(|d| d.bore);
    let c = config();
    let r = bore.map_or(c.radius_m, |b| b.radius_m) as f32;
    let end = 11.0 + bore.map_or(c.length_m, |b| b.length_m) as f32;
    let radial = (glam::Vec2::new(p.y - r, p.z)).length();
    if let Some((bore, roof)) = bore.and_then(|b| Some((b, b.roof()?))) {
        // The hub side of a wheel's roof is open space, endcaps included.
        if radial < roof - ROOF_SHELL_M { return wheel_frame(bore, roof, p, radial).unwrap_or(B::Air); }
        if let Some(b) = wheel_roof(bore, roof, p, radial) { return b; }
    }
    if let Some(deck) = deck {
        if let Some(b) = deck.block(p) { return b; }
    } else if let Some(plan) = wing {
        if wing_doorway(p) { return B::Air; }
        if let Some(b) = station::sealed_block(plan, p.floor().as_ivec3() - wing_origin()) {
            return b;
        }
    }
    // A long cylinder's daylight: lit clusters strung down the axis.
    if bore.is_some_and(|b| b.sun) && radial < 0.75 && (11.0..end).contains(&p.x)
        && (p.x as i32).rem_euclid(8) < 2 { return B::Sunstone; }
    let cylinder = (9.0..end + c.shell_m as f32).contains(&p.x)
        && radial < r + c.shell_m as f32;
    let hollow = (11.0..end).contains(&p.x) && radial < r;
    let passage = (THROAT_X_M..11.0).contains(&p.x) && (0.0..3.0).contains(&p.y) && p.z.abs() < 1.5;
    let tunnel = (THROAT_X_M..11.0).contains(&p.x) && (-1.0..4.0).contains(&p.y) && p.z.abs() < 2.5;
    let hatch = HATCH_X.contains(&(p.x.floor() as i32));
    if passage {
        if hatch { return B::SteelBlock; }
        return B::Air;
    }
    if hollow { return B::Air; }
    if cylinder || tunnel {
        // The throat mouth is a lit frame, so the way in shows from the rim.
        if (THROAT_X_M..THROAT_X_M + 1.0).contains(&p.x) { return B::LightStrip; }
        if hatch && (0.0..4.0).contains(&p.y) && p.z.abs() < 2.5 {
            return B::CopperBlock;
        }
        if let Some(b) = drum_hull(p, r, end, radial) { return b; }
        if p.y > 2.0 * r - 1.0 && (p.x.floor() as i32).rem_euclid(4) == 0
            && radial < r + 1.0 && p.z.abs() < 1.0 { return B::GlowCap; }
        return B::SteelBlock;
    }
    B::Air
}

/// Spun drum hull, styled after a film-era centrifuge: white inner panels on
/// a steel frame, four lit lines running the drum's length between the panel
/// rows, and two glazed bands right round the hull so the stars wheel past
/// underfoot and overhead. Endcap faces are panelled with a hazard ring at the
/// rim. Only newly built habitats take this; built hulls keep their blocks.
fn drum_hull(p: Vec3, r: f32, end: f32, radial: f32) -> Option<B> {
    let inner = radial < r + 1.0;
    if (11.0..end).contains(&p.x) && radial >= r {
        let x = p.x - 11.0;
        let len = end - 11.0;
        // Viewport bands a quarter of the way in from each end, two metres wide.
        let band = |c: f32| (x - c).abs() < 1.0;
        if band(len * 0.25) || band(len * 0.75) { return Some(B::WindowGlass); }
        if !inner {
            // Approach lights along the top of the hull, facing the keel and rim.
            let spine = p.y > r && p.z.abs() < 1.0 && (x as i32).rem_euclid(4) == 1;
            return Some(if spine { B::LightStrip } else { B::SteelBlock });
        }
        let angle = p.z.atan2(p.y - r).rem_euclid(std::f32::consts::TAU);
        // Panel rows stay about three metres wide whatever the bore: twelve round the config drum.
        let rows = (r * 2.0).round().max(4.0);
        let row = angle / std::f32::consts::TAU * rows;
        let row_m = std::f32::consts::TAU * r / rows;
        // Light lines sit on the seams at 45 degrees off the vertical.
        // Four lines on a small drum; a wider bore keeps them about 25 m apart.
        let lines = (rows / 8.0).round().max(4.0);
        let line = row * lines / rows - 0.5;
        let light = (line - line.round()).abs() * rows / lines * row_m < 0.5;
        if light { return Some(B::LightStrip); }
        let seam = (row - row.round()).abs() * row_m < 0.5 || (x as i32).rem_euclid(4) == 3;
        return Some(if seam { B::SteelPlate } else { B::HullPanel });
    }
    // Endcap inner faces: panelled, with a hazard ring at the rim.
    let cap = (10.0..11.0).contains(&p.x) || (end..end + 1.0).contains(&p.x);
    if cap && radial < r {
        return Some(if radial >= r - 1.0 { B::HazardPaint } else { B::HullPanel });
    }
    None
}

pub(super) fn build(world: &mut World, h: &mut Habitat) {
    if h.ready { return; }
    let scale = world.voxel_scale.meters();
    let n = scale.recip().round() as i32;
    let size = h.grid.size * n;
    let deck = h.deck().zip(h.wing).map(|(bore, seed)| Deck::new(bore, seed));
    let plan = h.wing.filter(|_| deck.is_none()).map(station::plan);
    let retrofit = h.retrofit;
    let total = (size.x * size.y * size.z) as usize;
    // A large bore is several drums of cells; it stands in about the same wall time.
    let batch = 2048 * h.grid.cells().div_ceil(2 * LEGACY_CELLS).clamp(1, 8);
    let end = (h.build_cursor + batch).min(total);
    let base = (h.origin + h.grid.min) * n;
    let mut edits = Vec::new();
    for i in h.build_cursor..end {
        let p = IVec3::new(i as i32 % size.x, i as i32 / (size.x * size.z),
            (i as i32 / size.x) % size.z);
        let local = (p.as_vec3() + Vec3::splat(0.5)) * scale + h.grid.min.as_vec3();
        let cell = base + p;
        if retrofit {
            // The drum is already built and may carry the player's repairs; only the
            // endcap doorway and cells outside it are written, never over existing blocks.
            if wing_doorway(local) {
                if world.get(cell) != B::Air { edits.push((cell, B::Air)); }
                continue;
            }
            let drum = legacy_box(local) && local.x < wing_origin().x as f32;
            if drum || world.get(cell) != B::Air { continue; }
        }
        let block = material_for(deck.as_ref(), plan.as_ref(), local);
        if block != B::Air { edits.push((cell, block)); }
    }
    world.set_many_mechanism(&edits);
    // A rejected write must not become a permanently missing hull cell.
    if edits.iter().any(|&(p, b)| world.get(p) != b) { return; }
    h.build_cursor = end;
    if end == total {
        h.ready = true;
        if h.retrofit { h.retrofit = false; } else { h.gas = vec![[-1.0; 2]; h.grid.cells()]; }
        h.dirty.extend(0..h.grid.cells());
    }
}
