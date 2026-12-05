//! The Fernwake orchard sends part of its harvest across the editable bridge.
//! Source, in-transit and market stock share a save record.
use super::{World, known, resident};
use crate::world::BlockId;
use engine_worldgen::{WorldSampleConfig, WorldType, fernwake};
use glam::{IVec3, Vec3};

pub(crate) const SELLER: u32 = 7;
pub(super) const MARKET_CAPACITY: u32 = 12;
pub(super) const LOAD: u32 = 4;
pub(super) const TRIP_STEPS: u8 = 30;
pub(super) const LOCAL_RESERVE: u32 = 1;
const TICKS_PER_STEP: u64 = (1.0 / engine_core::time::PLAYER_STEP_SECONDS + 0.5) as u64;
const BRIDGE_START: f32 = 490.0;
const BRIDGE_END: f32 = 533.0;

#[derive(Clone, Debug, Default)]
pub(crate) struct State {
    pub(super) cargo: u32,
    pub(super) progress: u8,
    pub(crate) market: u32,
    pub(super) last_crossing: Option<Route>,
    pub(super) cargo_lane: Option<Route>,
    route: Option<Route>,
    /// One capability slot on the cart body. Runtime only, not saved yet.
    pub(crate) attachment: Attachment,
    pub(crate) seed_stock: u32,
    /// Engine coupled to the cart: a second car doubles the load. Runtime only, not saved yet.
    pub(crate) coupled: bool,
}

/// Couple the engine to the cart while the cart is empty and idle.
pub(crate) fn couple(world: &mut World) -> bool {
    if !world.rules.systems.enabled("automation") {
        return false;
    }
    let f = &mut world.farming.freight;
    if f.cargo != 0 || f.progress != 0 || f.coupled {
        return false;
    }
    f.coupled = true;
    true
}

/// Read-only view for the dev engine: (attachment, seed_stock, coupled, cargo, progress, market).
pub(crate) fn snapshot(world: &World) -> (String, u32, bool, u32, u8, u32) {
    let f = &world.farming.freight;
    (format!("{:?}", f.attachment), f.seed_stock, f.coupled, f.cargo, f.progress, f.market)
}

/// Uncouple only when the cart is empty and idle.
pub(crate) fn uncouple(world: &mut World) -> bool {
    let f = &mut world.farming.freight;
    if !f.coupled || f.cargo != 0 || f.progress != 0 {
        return false;
    }
    f.coupled = false;
    true
}

/// Dock a counted stack into market stock (saved). Returns the count accepted;
/// a full dock accepts none and the caller keeps the remainder.
pub(crate) fn dock_deliver(world: &mut World, count: u32) -> u32 {
    if !world.rules.systems.enabled("automation") {
        return 0;
    }
    let f = &mut world.farming.freight;
    let n = count.min(f.free_space());
    f.market += n;
    n
}

/// What the single cart body carries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Attachment {
    #[default]
    None,
    /// Takes bigger loads per trip.
    Loader,
    /// Powers the cart so a trip takes two steps at a time.
    Battery,
    /// Plants from carried seed stock; one unit per completed plant action.
    Seeder,
}

/// Seed units a seeder holds at most. Runtime only, not saved yet.
pub(crate) const SEED_CAPACITY: u32 = 16;

/// Move seed units into the hitched seeder. Returns the number loaded.
pub(crate) fn load_seed(world: &mut World, units: u32) -> u32 {
    let f = &mut world.farming.freight;
    if f.attachment != Attachment::Seeder {
        return 0;
    }
    let want = units.min(SEED_CAPACITY - f.seed_stock);
    let have = world.inventory.count_item(crate::world::inventory::Item::Block(BlockId::Sapling));
    let n = want.min(have);
    if n == 0 || !world.inventory.remove_item(crate::world::inventory::Item::Block(BlockId::Sapling), n) {
        return 0;
    }
    world.farming.freight.seed_stock += n;
    n
}

/// Return carried seed units to the player's inventory; leftovers stay aboard.
pub(crate) fn unload_seed(world: &mut World) -> u32 {
    let stock = world.farming.freight.seed_stock;
    if stock == 0 {
        return 0;
    }
    let item = crate::world::inventory::Item::Block(BlockId::Sapling);
    let (put, _left) = world.inventory.try_insert(crate::world::inventory::ItemStack::new(item, stock));
    world.farming.freight.seed_stock -= put;
    put
}

/// Complete one plant action: spends exactly one seed unit, or refuses.
pub(crate) fn plant_once(world: &mut World) -> bool {
    if !world.rules.systems.enabled("automation") {
        return false;
    }
    let f = &mut world.farming.freight;
    if f.attachment != Attachment::Seeder || f.seed_stock == 0 {
        return false;
    }
    f.seed_stock -= 1;
    true
}

/// Plant one sapling in the open cell on solid ground nearest the player's eye;
/// seed is spent only when the block is committed.
pub(crate) fn plant_at(world: &mut World, eye: Vec3) -> bool {
    if !world.rules.systems.enabled("automation") {
        return false;
    }
    let f = &world.farming.freight;
    if f.attachment != Attachment::Seeder || f.seed_stock == 0 {
        return false;
    }
    let top = (eye / world.voxel_scale.meters()).floor().as_ivec3();
    for dy in 0..4 {
        let cell = top - IVec3::Y * dy;
        if world.get(cell) == BlockId::Air && world.get(cell - IVec3::Y).is_solid() {
            if super::effects::replace(world, cell, BlockId::Air, BlockId::Sapling).is_err() {
                return false;
            }
            world.farming.freight.seed_stock -= 1;
            return true;
        }
    }
    false
}

/// Hitch action from the clerk page: 0 none, 1 loader, 2 battery, 3 seeder, 4 toggle coupling.
pub(crate) fn hitch(world: &mut World, code: u8, eye: Vec3) -> Result<(), &'static str> {
    let ok = match code {
        0 => attach(world, Attachment::None),
        1 => attach(world, Attachment::Loader),
        2 => attach(world, Attachment::Battery),
        3 => attach(world, Attachment::Seeder),
        4 if world.farming.freight.coupled => uncouple(world),
        4 => couple(world),
        5 => load_seed(world, 4) > 0,
        6 => plant_at(world, eye),
        7 => unload_seed(world) > 0,
        _ => false,
    };
    if ok { Ok(()) } else { Err("Cart Must Be Empty") }
}

impl Attachment {
    fn load(self) -> u32 {
        if self == Self::Loader { LOAD * 2 } else { LOAD }
    }
    fn speed(self) -> u8 {
        if self == Self::Battery { 2 } else { 1 }
    }
}

/// Fit an attachment while the cart is empty. Returns false when refused.
pub(crate) fn attach(world: &mut World, attachment: Attachment) -> bool {
    let f = &mut world.farming.freight;
    if f.cargo != 0 || f.seed_stock != 0 {
        return false;
    }
    if attachment != Attachment::None && !world.rules.systems.enabled("automation") {
        return false;
    }
    world.farming.freight.attachment = attachment;
    true
}

impl State {
    pub(crate) fn free_space(&self) -> u32 {
        MARKET_CAPACITY - self.market - self.cargo
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Route {
    North = 1,
    South = 2,
    Blocked = 3,
    Unobserved,
}

impl Route {
    fn lane(self) -> Option<f32> {
        match self {
            Self::North => Some(47.0),
            Self::South => Some(49.0),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::North => "North Lane",
            Self::South => "South Lane",
            Self::Blocked => "Bridge Blocked",
            Self::Unobserved => "Bridge Unobserved",
        }
    }
}

pub(crate) fn active(cfg: &WorldSampleConfig) -> bool {
    engine_worldgen::features::enabled(cfg, engine_worldgen::features::Feature::Nursery) && fernwake::freight::active(cfg)
}

pub(crate) fn bench_cell(cfg: &WorldSampleConfig) -> IVec3 {
    let p = fernwake::freight::point(cfg, fernwake::freight::BENCH);
    (p / cfg.voxel_meters()).floor().as_ivec3()
}

/// Inspect both walking lanes at the actual bridge deck. Edited chunks that
/// are not resident are unknown, so they can never clear a route for delivery.
fn deck_y(cfg: &WorldSampleConfig) -> i32 {
    let scale = cfg.voxel_meters();
    let datum = fernwake::freight::point(cfg, Vec3::ZERO).y;
    (datum / scale - 0.5).ceil() as i32 - 1
}

fn crossing(world: &World, cfg: &WorldSampleConfig, deck: i32) -> Route {
    let scale = cfg.voxel_meters();
    let headroom = (1.8 / scale).ceil() as i32;
    let mut unknown = false;
    let mut lanes = [Route::North, Route::South];
    if world.farming.freight.cargo_lane == Some(Route::South) {
        lanes.swap(0, 1);
    }
    for lane in lanes {
        let Some(z) = lane.lane() else { continue };
        let z = (z / scale).floor() as i32;
        let mut clear = true;
        let mut lane_unknown = false;
        'lane: for x in (BRIDGE_START / scale) as i32..(BRIDGE_END / scale) as i32 {
            for dy in 0..=headroom {
                match known(world, IVec3::new(x, deck + dy, z)) {
                    None => lane_unknown = true,
                    Some(block) if dy == 0 && block.is_solid() => {}
                    Some(block) if dy > 0 && block.is_empty() => {}
                    Some(_) => {
                        clear = false;
                        break 'lane;
                    }
                }
            }
        }
        if clear && !lane_unknown {
            return lane;
        }
        unknown |= clear && lane_unknown;
    }
    if unknown {
        Route::Unobserved
    } else {
        Route::Blocked
    }
}

pub(super) fn service(world: &mut World) {
    let f = &world.farming;
    if f.clock % TICKS_PER_STEP != 0 {
        return;
    }
    let cfg = world.sample_config();
    if !active(&cfg) {
        return;
    }
    let surplus = f.nursery_stock.saturating_sub(LOCAL_RESERVE);
    let can_dispatch = surplus > 0 && f.freight.free_space() != 0;
    let deck = deck_y(&cfg);
    let scale = cfg.voxel_meters();
    let middle = IVec3::new(
        ((BRIDGE_START + BRIDGE_END) * 0.5 / scale) as i32,
        deck,
        (48.0 / scale) as i32,
    );
    let busy = f.freight.cargo != 0 || can_dispatch;
    if !busy && !resident(world, middle) {
        world.farming.freight.route = Some(Route::Unobserved);
        return;
    }
    let route = crossing(world, &cfg, deck);
    let f = &mut world.farming;
    let shipment = &mut f.freight;
    shipment.route = Some(route);
    if route != Route::Unobserved {
        shipment.last_crossing = Some(route);
    }
    if route.lane().is_none() || !busy {
        return;
    }
    shipment.cargo_lane = Some(route);
    if shipment.cargo == 0 {
        let load = shipment.attachment.load() * if shipment.coupled { 2 } else { 1 };
        shipment.cargo = load.min(surplus).min(shipment.free_space());
        f.nursery_stock -= shipment.cargo;
        return;
    }
    shipment.progress = (shipment.progress + shipment.attachment.speed()).min(TRIP_STEPS);
    if shipment.progress == TRIP_STEPS {
        shipment.market += shipment.cargo;
        shipment.cargo = 0;
        shipment.progress = 0;
        shipment.cargo_lane = None;
    }
}

pub(crate) fn status(world: &World) -> String {
    let f = &world.farming.freight;
    match f.route {
        Some(Route::Blocked) => "Bridge Blocked".into(),
        Some(route @ (Route::North | Route::South)) if f.cargo > 0 => {
            format!(
                "{} · {} in Transit · {} s",
                route.label(),
                f.cargo,
                TRIP_STEPS - f.progress
            )
        }
        None | Some(Route::Unobserved) => f.last_crossing.map_or_else(
            || "Bridge Unobserved".into(),
            |route| format!("Last Report · {}", route.label()),
        ),
        _ if f.market == MARKET_CAPACITY => "Receiving Stock Full".into(),
        _ => "Awaiting Surplus".into(),
    }
}

pub(super) fn supply_issue(world: &World) -> &'static str {
    let farming = &world.farming;
    let freight = &farming.freight;
    match freight.route.or(freight.last_crossing) {
        Some(Route::Blocked) => "Bridge blocked · restore one lane's deck and clear its headroom",
        Some(Route::Unobserved) if freight.cargo > 0 || farming.nursery_stock > LOCAL_RESERVE => {
            "Bridge out of view · inspect the crossing"
        }
        _ if freight.cargo > 0 => "Glowcaps are on the freight cart",
        _ if farming.nursery_stock <= LOCAL_RESERVE => "Nursery has no surplus · check the glowcap beds and intake",
        _ => "Waiting for the next cart",
    }
}

/// Temporary work stops for the people responsible for the active shipment.
/// Recruitment and player-assigned homes take priority in the resident mover.
pub(crate) fn work_goal(world: &World, resident_id: u32) -> Option<Vec3> {
    if !matches!(resident_id, super::watershed::SELLER | SELLER) {
        return None;
    }
    let f = &world.farming.freight;
    if f.cargo == 0 || f.route.and_then(Route::lane).is_none() {
        return None;
    }
    let cfg = world.sample_config();
    if !active(&cfg) {
        return None;
    }
    match resident_id {
        super::watershed::SELLER if f.progress < 6 => {
            fernwake::nursery(&cfg).map(|p| p - Vec3::new(2.0, 0.0, 1.0))
        }
        SELLER if f.progress >= TRIP_STEPS - 8 => Some(fernwake::freight::point(
            &cfg,
            fernwake::freight::CLERK - Vec3::Z * 2.0,
        )),
        _ => None,
    }
}

#[derive(Default)]
pub(crate) struct View {
    pub cart: Option<Vec3>,
    pub cart_yaw: f32,
    pub crates: Option<(Vec3, u32)>,
}

pub(crate) fn view(world: &World, viewer: Vec3) -> View {
    let state = &world.farming.freight;
    if (state.cargo == 0 && state.market == 0)
        || !(450.0..630.0).contains(&viewer.x)
        || !(10.0..88.0).contains(&viewer.z)
    {
        return View::default();
    }
    let cfg = world.sample_config();
    if !active(&cfg) {
        return View::default();
    }
    let scale = cfg.voxel_meters();
    let bench = fernwake::freight::point(&cfg, fernwake::freight::BENCH);
    let cell = bench_cell(&cfg);
    let crates = (state.market != 0
        && bench.distance_squared(viewer) < 35.0 * 35.0
        && resident(world, cell)
        && world.get(cell) == BlockId::Planks)
        .then(|| {
            (
                Vec3::new(bench.x, (cell.y + 1) as f32 * scale, bench.z),
                state.market.div_ceil(LOAD),
            )
        });
    View {
        cart: cart_position(world, &cfg),
        cart_yaw: 0.0,
        crates,
    }
}

fn cart_position(world: &World, cfg: &WorldSampleConfig) -> Option<Vec3> {
    let state = &world.farming.freight;
    let z = state
        .cargo_lane
        .and_then(Route::lane)
        .filter(|_| state.cargo != 0)?;
    let scale = cfg.voxel_meters();
    let deck = deck_y(cfg);
    let elapsed = if state.route.and_then(Route::lane).is_some() {
        (world.farming.clock % TICKS_PER_STEP) as f32 / TICKS_PER_STEP as f32
    } else {
        0.0
    };
    let t = (f32::from(state.progress) + elapsed) / f32::from(TRIP_STEPS);
    let x = BRIDGE_START + 0.6 + (BRIDGE_END - BRIDGE_START - 1.2) * t;
    let z = ((z / scale).floor() + 0.5) * scale;
    let cell = IVec3::new((x / scale).floor() as i32, deck, (z / scale).floor() as i32);
    let headroom = (0.6 / scale).ceil() as i32;
    (resident(world, cell)
        && world.get(cell).is_solid()
        && (1..=headroom)
            .all(|dy| known(world, cell + IVec3::Y * dy).is_some_and(BlockId::is_empty)))
    .then_some(Vec3::new(x, (deck + 1) as f32 * scale, z))
}
